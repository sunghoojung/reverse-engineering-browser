import {assertFloat32Smoke} from './check-origin-trace-package.mjs';
// Retained Float32 controller, native bridge and inert DOM/geometry model checks.
import assert from 'node:assert/strict';

import {runInNewContext} from 'node:vm';
import {readFile} from 'node:fs/promises';
import {join,resolve} from 'node:path';
import {readResearchUiApp} from './research-ui-app.mjs';
import {readResearchUiStylesheets} from './research-ui-stylesheets.mjs';
import {countTextSource} from './count-text-source.mjs';
const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms));
export async function checkFloat32Model(root) {
  const ui=runInNewContext(countTextSource+(await readFile(join(root,'apps/research-ui/evidence_package.js'),'utf8'))+'\n'+(await readFile(join(root,'apps/research-ui/float32_inspector.js'),'utf8'))+';({float32Bytes,float32ExpectedIdentity,isFloat32Report,createFloat32Controller,float32Unavailable})',
    {TextEncoder,TextDecoder,Uint8Array,DataView,crypto,atob,btoa,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,fetch});
  const fixture=JSON.parse(await readFile(join(root,'tools/fixtures/float32-v1.json'),'utf8')),request=fixture.request,report=fixture.result;
  const identities=await Promise.all([ui.float32ExpectedIdentity(request.input),ui.float32ExpectedIdentity(request.reference)]);
  assert(ui.isFloat32Report(report,request,identities));for(const protocol of ['http:','reb:'])assert.equal(ui.float32Unavailable(protocol),'');assert.match(ui.float32Unavailable('file:'),/need a backend/);
  for(const key of Object.keys(report)){const bad=structuredClone(report);bad[key]=null;assert.equal(ui.isFloat32Report(bad,request,identities),false,key);}
  for(const side of ['input','reference'])for(const key of Object.keys(report[side])){const bad=structuredClone(report);bad[side][key]='different';assert.equal(ui.isFloat32Report(bad,request,identities),false,side+'.'+key);}
  for(const [path,value] of [[['detail','start'],1],[['detail','rows',0,'byte_offset'],4],[['detail','rows',0,'input','bits'],'<svg onload=alert(1)>'],[['detail','rows',3,'input','value'],null],[['detail','rows',4,'input','value'],5],[['comparison','all_bits_equal'],true],[['comparison','finite_pairs'],5],[['comparison','status'],'equal'],[['comparison','maximum_relative_delta'],Infinity]]) {
    const bad=structuredClone(report);let at=bad;for(const key of path.slice(0,-1))at=at[key];at[path.at(-1)]=value;
    // Infinity sample already has null. The finite-row mutation below covers null rejection.
    if(path.join('.')==='detail.rows.3.input.value')at[path.at(-1)]=42;
    assert.equal(ui.isFloat32Report(bad,request,identities),false,path.join('.'));
  }
  const bytes=ui.float32Bytes(request.input);assert.equal(bytes.length,20);assert.equal(new DataView(bytes.buffer).getUint32(4,true),0x80000000);
  assert.throws(()=>ui.float32Bytes({...request.input,frames:3}),/layout/);
  assert.throws(()=>ui.float32Bytes({...request.input,source:{kind:'bits',words:['nan']}}),/eight/);
  assert.throws(()=>ui.float32Bytes({...request.input,source:{kind:'bytes',base64:'AA'}}),/canonical/);
  const response=()=>new Response(JSON.stringify(report),{headers:{'Content-Type':'application/json'}});
  const controller=ui.createFloat32Controller({fetcher:async()=>response()});await controller.run(request);assert.equal(controller.snapshot().status,'ready');assert.equal(controller.snapshot().stale,false);
  controller.invalidate();assert.equal(controller.snapshot().stale,true);assert(controller.snapshot().report);
  const queue=[];const asyncController=ui.createFloat32Controller({fetcher:()=>new Promise(resolve=>queue.push(resolve))});
  const until=async check=>{const start=Date.now();while(!check()){assert(Date.now()-start<2000);await delay(2);}};
  const old=asyncController.run(request);await until(()=>queue.length===1);const newer=asyncController.run(request);await until(()=>queue.length===2);queue[1](response());await newer;const current=asyncController.snapshot();queue[0](response());await old;await delay(2);assert.equal(asyncController.snapshot().report,current.report);assert.equal(asyncController.snapshot().revision,current.revision);
  const held=asyncController.run(request);await until(()=>queue.length===3);asyncController.cancel();await held;assert.equal(asyncController.snapshot().status,'cancelled');assert.equal(asyncController.snapshot().stale,true);queue[2](response());await delay(2);assert.equal(asyncController.snapshot().status,'cancelled');
  asyncController.clear();assert.equal(asyncController.snapshot().report,null);
  // No deadline: a comparison that takes seconds counts them until Cancel.
  {let clock=0;const slow=ui.createFloat32Controller({now:()=>clock,tickMs:5,fetcher:()=>new Promise(()=>{})});const running=slow.run(request);await until(()=>slow.snapshot().pending);assert.match(slow.snapshot().message,/locally… 0 s\. Cancel stops the comparison\./);
    clock=3400;await until(()=>/ 3 s\./.test(slow.snapshot().message));assert.equal(slow.snapshot().status,'loading');assert.equal(slow.snapshot().pending,true);
    slow.cancel();await running;assert.equal(slow.snapshot().pending,false);assert.equal(slow.snapshot().status,'cancelled');const settled=slow.snapshot().message;await delay(20);assert.equal(slow.snapshot().message,settled,'the ticker stops with the run');}
  for(const fetcher of [async()=>new Response('failure',{status:503}),async()=>new Response('{broken'),async()=>new Response(JSON.stringify({...report,profile:'other'}))]) {
    let fail=false;const c=ui.createFloat32Controller({fetcher:()=>fail?fetcher():response()});await c.run(request);const retained=c.snapshot().report;fail=true;await c.run(request);assert.equal(c.snapshot().status,'error');assert.equal(c.snapshot().report,retained);assert.equal(c.snapshot().stale,true);
  }
  await checkFloat32RevealModel();
  await checkFloat32ResponsiveOwnerModel(root);
  await checkFloat32HostLifecycle(root,fixture);
  await checkFloat32NativeBridge(root);
  console.log('PASS Float32 exact identity, closed report shapes, finite/nonfinite display, stale/latest/cancel, counted seconds with no deadline and streamed transport models (not rendered QA)');
}

// Keep Float32 on the shared driver's hit-tested, settled native wheel path.
// Pane centers can belong to the nested sample list or a textarea instead.
function createFloat32ModelRevealer({context,wheel,record=()=>{}}) {
  // Geometry only: expressions run in an inert local VM, never a browser driver.
  const evaluate=async expression=>JSON.parse(JSON.stringify(runInNewContext(expression,context)));
  return async selector=>{
    for(let n=0;n<18;n++) {
      const movement=await evaluate(`(()=>{
        const node=document.querySelector(${JSON.stringify(selector)});
        if(!node)throw new Error('Missing Float32 control: '+${JSON.stringify(selector)});
        const r=node.getBoundingClientRect();
        for(let p=node.parentElement;p;p=p.parentElement){
          const s=getComputedStyle(p),b=p.getBoundingClientRect();
          if(!['auto','scroll'].includes(s.overflowY)||p.scrollHeight<=p.clientHeight+1)continue;
          const panel=document.querySelector('#tools-panel-float32'),shell=document.querySelector('#screen-tools > .tools-shell');
          let owner=p===panel?'#tools-panel-float32':null,stickyBottom=b.top;
          // The existing <=760px layout makes this exact shell the scroll owner.
          // Its sticky tab row clips panel controls even when inside the shell.
          if(p===shell&&innerWidth<=760&&s.display==='block'&&panel.contains(node)) {
            owner='#screen-tools > .tools-shell';
            const tabs=document.querySelector('#screen-tools > .tools-shell > .tools-tabs');
            if(!tabs||getComputedStyle(tabs).position!=='sticky')throw new Error('Missing responsive Float32 sticky tab boundary');
            stickyBottom=tabs.getBoundingClientRect().bottom;
          }
          const top=Math.max(0,b.top,stickyBottom)+8,bottom=Math.min(innerHeight,b.bottom)-8;
          if(r.top>=top&&r.bottom<=bottom)continue;
          const geometry={id:p.id,className:p.className,display:s.display,overflowY:s.overflowY,
            top:b.top,bottom:b.bottom,clientHeight:p.clientHeight,scrollHeight:p.scrollHeight};
          if(!owner)throw new Error('Unexpected Float32 scroll owner: '+JSON.stringify({selector:${JSON.stringify(selector)},geometry,control:{top:r.top,bottom:r.bottom},clip:{top,bottom},viewport:{width:innerWidth,height:innerHeight}}));
          return {owner,deltaY:r.top<top?r.top-top:r.bottom-bottom,scrollTop:p.scrollTop,
            control:{top:r.top,bottom:r.bottom},clip:{top,bottom,stickyBottom},geometry,viewport:{width:innerWidth,height:innerHeight},
            neighbors:{page:document.scrollingElement?.scrollTop??0,screen:document.querySelector('#screen-tools')?.scrollTop??0,
              panel:owner==='#tools-panel-float32'?null:panel.scrollTop},
            textareas:[...p.querySelectorAll('textarea')].map(child=>child.scrollTop),
            samples:[...p.querySelectorAll('.float32-rows')].map(child=>child.scrollTop)};
        }
        return null;
      })()`);
      if(!movement)return;
      // Integral wheel pixels prevent a fractional border deficit from rounding
      // to no movement; the full control plus eight-pixel margin stays required.
      const deltaY=Math.sign(movement.deltaY)*Math.ceil(Math.abs(movement.deltaY));
      const receipt=await wheel(movement.owner,deltaY,'scrollbar');
      assert.equal(receipt.point.nested.length,0,'Float32 wheel landed in a nested scroller');
      const after=await evaluate(`(()=>{const p=document.querySelector(${JSON.stringify(movement.owner)});return {scrollTop:p.scrollTop,
        neighbors:{page:document.scrollingElement?.scrollTop??0,screen:document.querySelector('#screen-tools')?.scrollTop??0,
          panel:${movement.owner==='#tools-panel-float32'?'null':"document.querySelector('#tools-panel-float32').scrollTop"}},
        textareas:[...p.querySelectorAll('textarea')].map(child=>child.scrollTop),samples:[...p.querySelectorAll('.float32-rows')].map(child=>child.scrollTop)};})()`);
      record({selector,before:movement,deltaY,point:receipt.point,after});
      assert((after.scrollTop-movement.scrollTop)*deltaY>0,'Float32 owning pane did not move: '+JSON.stringify({selector,movement,after,point:receipt.point}));
      assert.deepEqual(after.samples,movement.samples,'Revealing a Float32 control scrolled the nested sample list');
      assert.deepEqual(after.textareas,movement.textareas,'Revealing a Float32 control scrolled an input textarea');
      assert.deepEqual(after.neighbors,movement.neighbors,'Revealing a Float32 control scrolled the page or another Tools pane');
    }
    assert.fail('Float32 control could not be reached through its owning scroll pane: '+selector);
  };
}

async function checkFloat32RevealModel() {
  const state={scrollTop:100,sampleTop:17,controlTop:840.25,controlHeight:28,wheels:0};
  const samples={get scrollTop(){return state.sampleTop;}};
  const pane={id:'tools-panel-float32',parentElement:null,scrollHeight:1200,clientHeight:686,
    get scrollTop(){return state.scrollTop;},getBoundingClientRect:()=>({top:190,bottom:876}),querySelectorAll:()=>[samples]};
  const control={parentElement:pane,getBoundingClientRect:()=>({top:state.controlTop-(state.scrollTop-100),bottom:state.controlTop+state.controlHeight-(state.scrollTop-100)})};
  const context={document:{querySelector:selector=>selector==='#tools-panel-float32'?pane:control},getComputedStyle:()=>({overflowY:'auto'}),innerHeight:900,innerWidth:1440};
  const wheel=async(owner,deltaY,mode)=>{
    assert.equal(owner,'#tools-panel-float32');assert.equal(mode,'scrollbar');assert(Number.isInteger(deltaY));state.wheels++;
    state.scrollTop=Math.min(514,Math.max(0,state.scrollTop+deltaY));
    return {point:{nested:[],mode}};
  };
  const receipts=[],reveal=createFloat32ModelRevealer({context,wheel,record:value=>receipts.push(value)});
  await reveal('#float32-run');assert.equal(state.wheels,1);assert.equal(receipts[0].deltaY,1);assert.equal(state.sampleTop,17);
  await reveal('#float32-run');assert.equal(state.wheels,1,'Visible control should not scroll');
  state.controlTop=100;await reveal('[data-float32-input="input"]');assert(state.scrollTop<100,'Input above the pane must use upward wheel movement');
  state.scrollTop=514;state.controlTop=1500;await assert.rejects(reveal('#float32-run'),/owning pane did not move/,'An unreachable margin must still fail at the scroll limit');
  state.scrollTop=100;state.controlTop=900;
  await assert.rejects(createFloat32ModelRevealer({context,wheel:async()=>({point:{nested:[]}})})('#float32-run'),/owning pane did not move/);
  await assert.rejects(createFloat32ModelRevealer({context,wheel:async()=>{state.sampleTop++;state.scrollTop++;return {point:{nested:[]}};}})('#float32-run'),/nested sample list/);
  await assert.rejects(createFloat32ModelRevealer({context,wheel:async()=>({point:{nested:[{id:'wrong-owner'}]}})})('#float32-run'),/landed in a nested/);
  console.log('PASS Float32 reveal owning-pane progress, independent nested-list offsets, fractional edges, upward motion and blocked-wheel controls (geometry model; not rendered QA)');
}

async function checkFloat32ResponsiveOwnerModel(root) {
  const css=await readResearchUiStylesheets(join(root,'apps/research-ui'));
  assert.match(css,/@media \(max-width: 760px\)[\s\S]+?#screen-tools:not\(\[hidden\]\), \.tools-shell \{ overflow: auto; \}\s*\.tools-shell \{ display: block; \}\s*\.tools-tabs \{ position: sticky; top: 0;/);
  for(const width of [600,360]) {
    const state={outer:100,sample:17,textarea:9,page:0,screen:0,panel:0,target:900,width,display:'block',sticky:true,foreign:false};
    const rows={get scrollTop(){return state.sample;}},textarea={get scrollTop(){return state.textarea;}};
    const shell={id:'',className:'tools-shell',parentElement:null,clientHeight:584,scrollHeight:2200,
      get scrollTop(){return state.outer;},getBoundingClientRect:()=>({top:192,bottom:776}),querySelectorAll:selector=>selector==='textarea'?[textarea]:[rows]};
    const panel={id:'tools-panel-float32',parentElement:shell,clientHeight:1800,scrollHeight:1800,contains:node=>node===control,
      get scrollTop(){return state.panel;},getBoundingClientRect:()=>({top:228-state.outer,bottom:2028-state.outer})};
    const control={parentElement:panel,getBoundingClientRect:()=>({top:state.target-(state.outer-100),bottom:state.target+28-(state.outer-100)})};
    const tabs={getBoundingClientRect:()=>({bottom:228})};
    const document={scrollingElement:{get scrollTop(){return state.page;}},querySelector:selector=>({
      '#tools-panel-float32':panel,'#screen-tools > .tools-shell':state.foreign?{}:shell,
      '#screen-tools > .tools-shell > .tools-tabs':tabs,'#screen-tools':{get scrollTop(){return state.screen;}}
    }[selector]??control)};
    const context={document,get innerWidth(){return state.width;},innerHeight:800,
      getComputedStyle:node=>node===tabs?{position:state.sticky?'sticky':'static'}:{overflowY:'auto',display:state.display}};
    const wheel=async(owner,delta,mode)=>{assert.equal(owner,'#screen-tools > .tools-shell');assert.equal(mode,'scrollbar');state.outer=Math.min(1616,Math.max(0,state.outer+delta));return {point:{nested:[],mode}};};
    const receipts=[],reveal=createFloat32ModelRevealer({context,wheel,record:value=>receipts.push(value)});
    await reveal('#float32-run');assert.equal(receipts[0].before.clip.top,236);assert.equal(state.sample,17);assert.equal(state.textarea,9);
    state.target=220;await reveal('[data-float32-input="input"]');assert(state.outer<100,'Sticky tabs must remain above the full revealed control');
    state.outer=1616;state.target=2400;await assert.rejects(reveal('#float32-run'),/owning pane did not move/,'Narrow saturation must not waive the margin');
    for(const mutate of [()=>state.foreign=true,()=>state.width=761,()=>state.display='grid']) {
      state.foreign=false;state.width=width;state.display='block';state.outer=100;state.target=900;mutate();
      await assert.rejects(reveal('#float32-run'),/Unexpected Float32 scroll owner/);
    }
    state.foreign=false;state.width=width;state.display='block';state.sticky=false;
    await assert.rejects(reveal('#float32-run'),/sticky tab boundary/);state.sticky=true;
    for(const key of ['sample','textarea','page','screen','panel']) {
      state.outer=100;state.target=900;
      await assert.rejects(createFloat32ModelRevealer({context,wheel:async(...args)=>{const receipt=await wheel(...args);state[key]++;return receipt;}})('#float32-run'),/scrolled/);
    }
  }
  console.log('PASS Float32 exact responsive shell, sticky-tab clipping, narrow up/down movement and foreign/wide/nested/page ownership rejection (geometry model; not rendered QA)');
}


async function checkFloat32HostLifecycle(root, fixture) {
  // Narrow DOM adapter, executing the real mounted panel and host refresh path.
  // No pixel, native-form-validation or browser-interaction claim is made here.
  class Node {
    constructor(value='') { this._value=value;this.checked=false;this.disabled=false;this.hidden=false;this.dataset={};this.listeners={};this.children=[];this.textContent='';this.parent={hidden:false};this.className='';this.id='';this.optionValues=false; }
    get value(){return this._value;}
    set value(value){this._value=this.optionValues&&!this.children.some(node=>node.value===value)?'':value;}
    append(...nodes){this.children.push(...nodes);}
    replaceChildren(...nodes){this.children=nodes;if(this.optionValues)this.value=this._value;}
    add(node){this.children.push(node);}
    querySelector(selector){for(const node of this.children){if(selector.startsWith('.')&&node.className.split(' ').includes(selector.slice(1))||selector.startsWith('#')&&node.id===selector.slice(1))return node;const child=node.querySelector?.(selector);if(child)return child;}return null;}
    closest(){return this.parent;}
    setAttribute(){}
    addEventListener(name,callback){this.listeners[name]=callback;}
  }
  const nodes=new Map(),n=(selector,value='')=>{const node=new Node(value);nodes.set(selector,node);return node;};
  for(const selector of ['#float32-status','#float32-run','#float32-cancel','#float32-clear','#float32-example','#float32-reference-fields','#float32-reference-enabled','#float32-result','form'])n(selector);
  for(const selector of ['#float32-absolute','#float32-relative','#float32-ulps'])n(selector,'0');
  for(const side of ['input','reference'])for(const [field,value] of [['kind','bits'],['endian','float32-le'],['channels','1'],['frames','0'],['input',''],['artifact','']])n(`[data-float32-${field}="${side}"]`,value);
  const container=new Node();container.querySelector=selector=>nodes.get(selector)||nodes.get('#float32-result').querySelector(selector);
  const field=(side,name)=>nodes.get(`[data-float32-${name}="${side}"]`);
  for(const side of ['input','reference'])field(side,'artifact').optionValues=true;
  const screen=new Node(),state={toolsTab:'float32',artifacts:[],artifactEtag:null,artifactRefreshing:false,sessionMode:'live',openArtifactIds:[],selectedArtifactId:null};
  let catalog=[],catalogStatus=200,catalogValid=true,analysisCalls=0,hold=false;
  const held=[];
  const responseFor=request=>{
    const result=structuredClone(fixture.result);
    for(const side of ['input','reference'])if(request[side]?.source.kind==='artifact')Object.assign(result[side],{origin:'verified_artifact',session_id:request[side].source.session_id,artifact_id:request[side].source.artifact_id});
    if(!request.reference){result.reference=null;result.reference_summary=null;result.comparison=null;for(const row of result.detail.rows){row.reference=null;row.difference=null;}}
    return new Response(JSON.stringify(result));
  };
  const document={activeElement:null,createElement:()=>new Node(),querySelector:selector=>selector==='#tools-panel-float32'?container:selector==='#screen-tools'?screen:{hidden:true}};
  const env={TextEncoder,TextDecoder,Uint8Array,DataView,crypto,atob,btoa,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,location:{protocol:'http:'},document,
    Option:function(text,value){const option=new Node(value);option.textContent=text;return option;},state,isArtifactResponse:body=>body.valid!==false,
    canvasGalleryVisible:()=>false,retireCanvasPreviews(){},
    renderShellStatus(){},renderSourceHealth(){},renderSources(){},loadArtifactContent(){},nativeCanvasCaptureDisplayLimit:20,evidencePackagePanel:{sync(){}},evidenceWorkspace:{sync(){}},renderFingerprintActivity(){},
    fetch:async(url,options)=>{
      if(url.startsWith('/api/artifacts'))return {status:catalogStatus,ok:catalogStatus===200,headers:new Headers(),json:async()=>({artifacts:catalog,valid:catalogValid})};
      assert.equal(url,'/api/float32/compare');analysisCalls++;const request=JSON.parse(options.body);
      if(hold)return new Promise(resolve=>held.push(()=>resolve(responseFor(request))));return responseFor(request);
    }};
  const app=await readResearchUiApp(root);
  const section=(start,end)=>{const first=app.indexOf(start),last=app.indexOf(end,first);assert(first>=0&&last>first);return app.slice(first,last);};
  // refreshArtifacts ends source_loading.js.
  const loading=await readFile(join(root,'apps/research-ui/source_loading.js'),'utf8');
  const api=runInNewContext(countTextSource+(await readFile(join(root,'apps/research-ui/source_facts.js'),'utf8'))+'\n'+(await readFile(join(root,'apps/research-ui/evidence_package.js'),'utf8'))+'\n'+(await readFile(join(root,'apps/research-ui/float32_inspector.js'),'utf8'))+'\n'+
    section('      function sourceIdentity(','      function capturedSources(')+section('      const float32Panel =','\n')+'\n'+section('      function syncFloat32Panel(','      function renderTools()')+loading.slice(loading.indexOf('      async function refreshArtifacts()'))+';({panel:float32Panel,refreshArtifacts,syncFloat32Panel})',env);
  const panel=api.panel,snapshot=panel.controller.snapshot,select=field('input','artifact');
  let refreshCalls=0;const refresh=panel.refresh;panel.refresh=()=>{refreshCalls++;refresh();};
  const update=async(artifacts,status=200,valid=true)=>{catalog=artifacts;catalogStatus=status;catalogValid=valid;await api.refreshArtifacts();};
  const until=async(check,message)=>{const start=Date.now();while(!check()){assert(Date.now()-start<2000,message);await delay(2);}};
  const edit=(side,name,value)=>{field(side,name).value=value;container.listeners.input({target:{matches:()=>true}});};
  const submit=async()=>{nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>!snapshot().pending,'Panel submission did not settle');};
  const key=artifact=>JSON.stringify([artifact.session_id,artifact.artifact_id,artifact.sha256,artifact.byte_size]);
  const artifact={session_id:'11',artifact_id:'7',sha256:fixture.result.input.sha256,byte_size:20,kind:'bytecode_buffer',sensitive:false};
  const second={...artifact,artifact_id:'8'};
  api.syncFloat32Panel();assert.equal(select.children.length,1);
  await update([artifact]);assert.equal(state.artifacts.length,1);assert.equal(select.children.length,2,'Ordinary host refresh must expose newly retained artifacts');assert.equal(analysisCalls,0);
  await update([artifact,{...artifact,artifact_id:'30',sensitive:true},{session_id:'11',artifact_id:'31',sha256:artifact.sha256,byte_size:20,kind:'bytecode_buffer'}]);assert.equal(select.children.length,2,'A sensitive or unflagged artifact is not offered');await update([artifact]);
  for(const side of ['input','reference']){field(side,'frames').value='5';field(side,'input').value=fixture.request[side].source.words.join(' ');}
  nodes.get('#float32-reference-enabled').checked=true;panel.controller.invalidate();await submit();assert.equal(snapshot().status,'ready');
  const priorReport=snapshot().report,details=nodes.get('#float32-result').querySelector('.float32-identity'),rows=nodes.get('#float32-result').querySelector('.float32-rows');details.open=true;rows.scrollTop=19;document.activeElement=select;
  edit('input','kind','artifact');edit('input','artifact',key(artifact));hold=true;nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>held.length===1,'Artifact comparison not held');
  const pendingRevision=snapshot().revision;await update([artifact,second]);assert.equal(select.children.length,3);assert.equal(select.value,key(artifact));assert.equal(snapshot().revision,pendingRevision);assert(snapshot().pending,'An unrelated arrival cancelled exact unchanged input');
  for(const [status,valid] of [[200,true],[304,true],[503,true],[200,false]]){const children=select.children;await update(catalog,status,valid);assert.equal(select.children,children);assert.equal(snapshot().revision,pendingRevision);assert(snapshot().pending);}
  assert.equal(nodes.get('#float32-result').querySelector('.float32-identity'),details);assert(details.open);assert.equal(rows.scrollTop,19);assert.equal(document.activeElement,select);
  const changed={...artifact,sha256:'0'.repeat(64)};await update([changed,second]);assert.equal(select.value,'');assert.equal(snapshot().pending,false);assert.equal(snapshot().stale,true);assert.equal(snapshot().report,priorReport);
  held.shift()();await delay(4);assert.equal(snapshot().report,priorReport,'Changed artifact accepted a late result');
  // Reset to a valid selection, then verify an observed-empty catalog retires it.
  await update([artifact]);edit('input','artifact',key(artifact));nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>held.length===1,'Second artifact comparison not held');await update([]);assert.equal(select.children.length,1);assert.equal(select.value,'');assert.equal(snapshot().pending,false);held.shift()();await delay(4);assert.equal(snapshot().report,priorReport);
  // An inactive remembered artifact must not cancel a newer raw-word draft/run.
  await update([artifact]);edit('input','artifact',key(artifact));edit('input','kind','bits');const draft=field('input','input').value;nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>held.length===1,'Raw comparison not held');const draftRevision=snapshot().revision;
  await update([changed]);assert.equal(snapshot().revision,draftRevision);assert(snapshot().pending);assert.equal(field('input','input').value,draft);held.shift()();await until(()=>!snapshot().pending,'Raw comparison did not finish');assert.equal(snapshot().status,'ready');
  await update([artifact]);edit('reference','kind','artifact');edit('reference','artifact',key(artifact));nodes.get('#float32-reference-enabled').checked=false;panel.controller.invalidate();
  nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>held.length===1,'Single-input comparison not held');const inactiveReferenceRevision=snapshot().revision;
  await update([]);assert.equal(snapshot().revision,inactiveReferenceRevision);assert(snapshot().pending,'An inactive reference cancelled a single-input run');held.shift()();await until(()=>!snapshot().pending,'Single-input comparison did not finish');assert.equal(snapshot().status,'ready');
  edit('reference','kind','bits');nodes.get('#float32-reference-enabled').checked=true;panel.controller.invalidate();
  // Neither another workspace nor another Tools tab should scan/rebuild this panel.
  const visibleRefreshes=refreshCalls;screen.hidden=true;await update([artifact]);assert.equal(refreshCalls,visibleRefreshes);screen.hidden=false;state.toolsTab='jwt';await update([second]);assert.equal(refreshCalls,visibleRefreshes);state.toolsTab='float32';api.syncFloat32Panel();assert.equal(refreshCalls,visibleRefreshes+1);assert.equal(select.children[1].value,key(second));
  hold=false;const retained=snapshot().report;
  for(const [name,value,pattern] of [['frames','1',/Byte length must match/],['input','not-hex',/eight lowercase/]]) {
    edit('input','frames','5');edit('input','input',draft);edit('input',name,value);const before=analysisCalls;await submit();assert.equal(analysisCalls,before);assert.equal(snapshot().status,'error');assert.match(snapshot().message,pattern);assert.equal(snapshot().report,retained);assert(snapshot().stale);
    const message=snapshot().message;for(const [status,valid] of [[200,true],[304,true],[503,true],[200,false]]){await update(catalog,status,valid);assert.equal(snapshot().message,message);assert.equal(nodes.get('#float32-status').textContent,message);}
    for(const changedCatalog of [[],[second]]){await update(changedCatalog);assert.equal(snapshot().message,message);assert.equal(nodes.get('#float32-status').textContent,message);}
    panel.refresh();assert.equal(snapshot().status,'error');assert.equal(nodes.get('#float32-status').textContent,message);
  }
  edit('input','frames','5');edit('input','input',draft);await submit();assert.equal(snapshot().status,'ready');assert.equal(snapshot().stale,false);
  // Preflight failure owns cancellation even if a caller changes DOM without an input event.
  hold=true;nodes.get('form').listeners.submit({preventDefault(){}});await until(()=>held.length===1,'Preflight cancellation comparison not held');field('input','frames').value='1';await submit();assert.equal(snapshot().status,'error');assert.match(snapshot().message,/Byte length must match/);const failed=snapshot();held.shift()();await delay(4);assert.equal(snapshot().revision,failed.revision);assert.equal(snapshot().status,'error');assert.equal(snapshot().report,failed.report);
  edit('input','kind','artifact');select.value='';await submit();assert.match(snapshot().message,/Choose one retained artifact/);panel.refresh();assert.equal(nodes.get('#float32-status').textContent,snapshot().message);
  assert(nodes.get('#float32-reference-fields').disabled===false);assert.equal(held.length,0);
  console.log('PASS Float32 mounted host new/changed/empty/unchanged/error catalogs, active-only cancellation, late ownership, hidden-panel gating, stable report DOM/drafts and persistent preflight/recovery (not rendered QA)');
}

// Exercise the exact JS embedded in the existing native smoke path. The model
// verifies mode/receipt ownership; with a URL the real controller and Rust API
// execute the fixed request. Neither result claims WebKit/native acceptance.
async function checkFloat32NativeBridge(root, backendURL=null) {
  const native=await readFile(join(root,'apps/research-ui/macos/OriginTraceApp+Navigation.swift'),'utf8');
  const start=native.indexOf("          if (typeof mountFloat32Inspector !== 'function'"),end=native.indexOf('          const artifacts =',start);
  assert(start>=0&&end>start,'Native Float32 smoke block missing');const block=native.slice(start,end);
  const request={protocol_version:1,input:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['80000000']}},reference:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['00000000']}},tolerances:{absolute:0,relative:0,ulps:0},detail:{start:0,limit:1}};
  const hash=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',Uint8Array.from(bytes))),n=>n.toString(16).padStart(2,'0')).join('');
  const report={profile:'binary32-finite-steps-v1',input:{sha256:await hash([0,0,0,128])},reference:{sha256:await hash([0,0,0,0])},
    detail:{rows:[{input:{bits:'80000000',sign_bit:1,class:'zero'},reference:{bits:'00000000',sign_bit:0,class:'zero'},difference:{absolute_delta:0,relative_delta:0,ulp_distance:0}}]},
    comparison:{raw_bytes_equal:false,all_bits_equal:false,all_numeric_equal:true,all_within_tolerance:true,finite_pairs:1,excluded_nonfinite_pairs:0,rms_delta:0}};
  const prefix=countTextSource+(await readFile(join(root,'apps/research-ui/evidence_package.js'),'utf8'))+'\n'+(await readFile(join(root,'apps/research-ui/float32_inspector.js'),'utf8'));
  for(const mode of ['offline','demo','fallback','live']) {
    const live=mode==='live';let calls=0;
    const env={TextEncoder,TextDecoder,Uint8Array,DataView,crypto,atob,btoa,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,window:{},location:{protocol:live?'http:':'reb:'},document:{querySelector:()=>({disabled:false})},
      fetch:async(path,options)=>{calls++;assert.equal(path,'/api/float32/compare');assert.deepEqual(JSON.parse(options.body),request);return fetch(backendURL+path,options);},
      fakeController:{run:async supplied=>{calls++;assert.deepEqual(JSON.parse(JSON.stringify(supplied)),request);},snapshot:()=>({pending:false,status:'ready',stale:false,report})}};
    const controller=backendURL?'createFloat32Controller()':'fakeController';
    const receipt=await runInNewContext(prefix+';const float32Panel={controller:'+controller+'};(async()=>{'+block+';return window.__rebSmokeFloat32;})()',env);
    const serialized=JSON.parse(JSON.stringify(receipt));assertFloat32Smoke(mode,serialized);assert.equal(calls,1);
    for(const bad of [{...serialized,module_ready:false},{...serialized,mode:live?'stored_native':'live_http'},{...serialized,run_disabled:true},{...serialized,output:{...serialized.output,input_bits:'00000000'}}])assert.throws(()=>assertFloat32Smoke(mode,bad));
  }
  if(!backendURL) {
    for(const state of [{pending:true,status:'ready',stale:false,report},{pending:false,status:'error',stale:false,report},{pending:false,status:'ready',stale:true,report}]) {
      const env={TextEncoder,TextDecoder,Uint8Array,DataView,crypto,atob,btoa,AbortController,setTimeout,clearTimeout,setInterval,clearInterval,fetch,window:{},location:{protocol:'http:'},document:{querySelector:()=>({disabled:false})},fakeController:{run:async()=>{},snapshot:()=>state}};
      await assert.rejects(runInNewContext(prefix+';const float32Panel={controller:fakeController};(async()=>{'+block+'})()',env),/did not complete/);
    }
  }
  console.log(backendURL?'PASS native-smoke JS projection through real controller/Rust API, exact signed-zero output in the live and the stored window (not WebKit)':'PASS native-smoke JS/receipt mode, module, completion, stale and wrong-output controls (not native runtime)');
}
