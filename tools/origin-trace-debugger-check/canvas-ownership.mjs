// Canvas gallery ownership and PNG admission through production functions,
// then the optional Canvas and Sources ownership receipt files.
import assert from 'node:assert/strict';
import {writeFile} from 'node:fs/promises';
import {sourceFactsUI, TrafficFixtureNode} from './harness.mjs';
import {canvasProductionRules, ownedArtifact, ownedContext, ownedDeferred, sourceOwnershipReceipt} from './sources-ownership.mjs';

// Canvas ownership uses the real catalog, reader, renderer and screen transition.
// Data URLs are inert authored text; no image is decoded by this fixture.
const canvasOwnershipReceipt=[];
const canvasText='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAAXNSR0IArs4c6QAAAARzQklUCAgICHwIZIgAAAANSURBVHicY/jPwPAfAAUAAf+JmT0dAAAAAElFTkSuQmCC';
async function canvasArtifact(id,text=canvasText,session='1') {
  return {...await ownedArtifact(id,text,session),kind:'canvas_data_url',mime_type:'text/plain',
    capture_origin:'canvas_to_data_url',execution_context_id:'0',creator_event_id:id,sensitive:true};
}
function canvasContext(patch={}) {
  const sourceAssignments=[];
  class CanvasNode extends TrafficFixtureNode {
    get parentElement(){return this.parentNode;}
    matches(selector){return selector==='details[open]'?this.tagName==='DETAILS'&&this.open:super.matches(selector);}
    focus(){document.activeElement=this;}
    set src(value){sourceAssignments.push(this);this.setAttribute('src',value);}get src(){return this.getAttribute('src')??'';}
  }
  const screen=new TrafficFixtureNode();screen.id='screen-signals';screen.hidden=patch.hidden??false;
  const navigation=new TrafficFixtureNode();
  const document={activeElement:null,createElement:tag=>new CanvasNode(tag),
    getElementById:id=>id==='screen-signals'?screen:id==='screen-other'?navigation:null,
    querySelector:selector=>selector==='#screen-signals'?screen:navigation,
    querySelectorAll:selector=>selector==='.screen'?[screen]:[]};
  const elements=Object.fromEntries(['signalRenderList','signalRenderCount','signalRenderSummary'].map(key=>[key,new TrafficFixtureNode()]));
  let context, events=[];
  const canvasEvents=artifacts=>artifacts.map(artifact=>({category:'canvas',type:'api_call',operation:'canvas.toDataURL',payload:Buffer.from('canvas.toDataURL').toString('hex'),
    session_id:artifact.session_id,process_id:1,frame_id:'1',sequence_number:artifact.creator_event_id,monotonic_time_ns:artifact.creator_event_id}));
  context=ownedContext({functions:['canvasReadbackName','canvasCallLabel','canvasRenderCaptures','canvasPreview','renderCanvasCapture','renderFingerprintRendering','showScreen'],
    document,elements,nativeCanvasDrawingMethods:new Set(),nativeCanvasCallLimit:128,
    integerValue:(event,key)=>BigInt(event[key]),integerText:(event,key)=>String(event[key]),signalOperation:event=>event.operation,
    compareDecimalFields:(left,right,key)=>Number(BigInt(left[key])-BigInt(right[key])),
    // The stored session is read; check-fingerprint-vm-session.mjs covers the read and what is kept with it.
    signalReadStatus:()=>'complete',signalCountText:String,canvasCapturesOf:events=>context.sandbox.canvasRenderCaptures(events),
    textElement:(tag,className,text)=>{const node=new CanvasNode(tag);node.className=className;node.textContent=text;return node;},
    signalEventKey:event=>`${event.session_id}:${event.sequence_number}`,matchingSignalProfileFamily:()=>null,
    renderSignalSurfaceOverview(){},renderFingerprintActivity(){context.api.renderFingerprintRendering(events);},
    investigationBeforeScreen(){},float32Panel:{cancel(){}},evidenceWorkspace:{sync(){},setVisible(){}},
    ...patch,state:{signalView:'rendering',canvasImageCaptureEnabled:true,canvasRenderCaptures:[],...patch.state}});
  return {...context,screen,elements,sourceAssignments,events(artifacts){events=canvasEvents(artifacts);},render(){context.api.renderFingerprintRendering(events);}};
}
async function canvasSettled(context) {
  for(let attempt=0;attempt<1000;attempt++) {
    if(!(context.state.canvasPreviewReads?.size)) return;
    await new Promise(resolve=>setTimeout(resolve,1));
  }
  assert.fail('Canvas fixture did not settle');
}
function canvasAccounting(context) {
  const loaded=context.state.artifacts.filter(value=>value.kind==='canvas_data_url'&&value.content!==undefined);
  const reserved=[...(context.state.canvasPreviewOwners?.values()??[])].reduce((sum,owner)=>sum+owner.artifact.byte_size*2,0);
  const textBytes=loaded.reduce((sum,artifact)=>sum+artifact.content.length*2,0);
  // One gallery page of previews of any size: memory follows the page.
  assert(loaded.length<=24);assert(textBytes<=reserved);
  assert((context.state.canvasPreviewOwners?.size??0)<=24);assert((context.state.canvasPreviewReads?.size??0)<=2);
  return {loaded:loaded.length,reservedUTF16Bytes:reserved,retainedUTF16Bytes:textBytes};
}
{
  const original=await canvasArtifact('1');let catalog=[],reads=0;
  const context=canvasContext({hidden:true,fetch:async url=>url.startsWith('/api/artifacts?')
    ? Response.json({count:catalog.length,artifacts:catalog}) : (reads++,new Response(canvasText))});
  for(let total=24;total<=480;total+=24) {
    catalog=Array.from({length:total},(_,index)=>({...original,artifact_id:String(index+1),creator_event_id:String(index+1)}));
    await context.api.refreshArtifacts();assert.equal(context.state.artifactReceiverError,null);canvasAccounting(context);
  }
  assert.equal(reads,0);assert.equal(context.state.artifacts.length,480);
  await context.api.loadArtifactContent(context.state.artifacts[0]);assert.equal(reads,0,'Generic selected-source loads cannot bypass Canvas ownership');
  canvasOwnershipReceipt.push({test:'20_hidden_catalogs_480_descriptors',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  const original=await canvasArtifact('1');let catalog=[],reads=0,maxReads=0,maxLoaded=0,rawReservations=0,maxRawReservations=0;
  const context=canvasContext({fetch:async url=>url.startsWith('/api/artifacts?')
    ? Response.json({count:catalog.length,artifacts:catalog}) : (reads++,new Response(canvasText))});
  context.sandbox.sourceFactsReadBytes=async(...args)=>{
    maxReads=Math.max(maxReads,context.state.canvasPreviewReads.size);canvasAccounting(context);
    rawReservations+=args[1];maxRawReservations=Math.max(maxRawReservations,rawReservations);assert(rawReservations<=4*1024*1024);
    try{return await sourceFactsUI.sourceFactsReadBytes(...args);}finally{rawReservations-=args[1];}
  };
  for(let total=24;total<=480;total+=24) {
    catalog=Array.from({length:total},(_,index)=>({...original,artifact_id:String(index+1),creator_event_id:String(index+1)}));
    context.events(catalog);await context.api.refreshArtifacts();await canvasSettled(context);
    assert.equal(context.state.artifactReceiverError,null);maxLoaded=Math.max(maxLoaded,canvasAccounting(context).loaded);
  }
  assert.equal(reads,480);assert.equal(maxReads,2);assert.equal(maxLoaded,24);
  const retained=context.state.artifacts.filter(artifact=>artifact.content!==undefined);
  assert.equal(retained[0].artifact_id,'457');assert.equal(context.elements.signalRenderList.querySelectorAll('img').length,24);
  for(let refresh=0;refresh<20;refresh++)context.render();await canvasSettled(context);assert.equal(reads,480,'Stable gallery must not churn');
  const detached=[...context.elements.signalRenderList.querySelectorAll('img')];assert(detached.every(image=>image.src===canvasText));
  context.state.signalView='activity';context.render();assert.equal(context.elements.signalRenderList.children.length,0);
  assert(detached.every(image=>!image.getAttribute('src')));assert.equal(canvasAccounting(context).loaded,0);
  context.state.signalView='rendering';context.events(context.state.artifacts.slice(0,3));context.render();await canvasSettled(context);
  assert.equal(canvasAccounting(context).loaded,3);assert(context.state.artifacts.slice(0,3).every(artifact=>artifact.content===canvasText));
  context.api.showScreen('other',{classList:{contains:()=>true}});assert.equal(canvasAccounting(context).loaded,0);
  assert.equal(context.elements.signalRenderList.children.length,0);assert.equal(context.state.artifacts.length,480);
  canvasOwnershipReceipt.push({test:'visible_growth_rollover_stable_scope_activity_navigation',status:'passed',maxReads,maxRawReadBufferReservations:maxRawReservations,maxRetained:maxLoaded,retainedDescriptors:480,afterNavigation:canvasAccounting(context)});
}
{
  // Past the former 2 MiB preview and 8 MiB gallery caps: every preview on
  // the page loads, two at a time, and an unchanged gallery never rereads.
  const large='data:image/png;base64,'+'A'.repeat(3*1024*1024),original=await canvasArtifact('1',large);let reads=0;
  const artifacts=Array.from({length:24},(_,index)=>({...original,artifact_id:String(index+1),creator_event_id:String(index+1)}));
  const context=canvasContext({state:{artifacts},fetch:async()=>{reads++;return new Response(large);}});
  context.events(artifacts);context.render();await canvasSettled(context);
  assert.equal(reads,24);assert.equal(canvasAccounting(context).loaded,24);
  assert(artifacts.every(value=>value.content===large&&!value.canvasPreviewNotice&&!value.contentTruncated));
  for(let refresh=0;refresh<30;refresh++)context.render();await canvasSettled(context);assert.equal(reads,24);
  canvasOwnershipReceipt.push({test:'previews_of_any_size_load_without_reload_churn',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  // Every readback, newest first, 24 a page. Only the shown page owns text.
  const original=await canvasArtifact('1');let reads=0;
  const artifacts=Array.from({length:50},(_,index)=>({...original,artifact_id:String(index+1),creator_event_id:String(index+1)}));
  const context=canvasContext({state:{artifacts},fetch:async()=>{reads++;return new Response(canvasText);}});
  const pager=()=>context.elements.signalRenderList.querySelectorAll('.signal-render-page');
  const loaded=()=>artifacts.filter(value=>value.content!==undefined).map(value=>Number(value.artifact_id)).sort((a,b)=>b-a);
  context.events(artifacts);context.render();await canvasSettled(context);
  assert.equal(context.elements.signalRenderCount.textContent,'50');
  assert.equal(context.elements.signalRenderSummary.textContent,'Readbacks 1-24 of 50, newest first');
  assert.deepEqual(pager().map(button=>[button.textContent,button.disabled]),[['Newer',true],['Older',false]]);
  assert.match(context.elements.signalRenderList.querySelector('nav').textContent,/^NewerPage 1 of 3Older$/);
  assert.equal(context.elements.signalRenderList.querySelectorAll('img').length,24);assert.deepEqual(loaded(),Array.from({length:24},(_,i)=>50-i));
  pager()[1].focus();pager()[1].click();await canvasSettled(context);
  assert.equal(context.elements.signalRenderSummary.textContent,'Readbacks 25-48 of 50, newest first');
  assert.deepEqual(loaded(),Array.from({length:24},(_,i)=>26-i));canvasAccounting(context);
  pager()[1].click();await canvasSettled(context);
  assert.equal(context.elements.signalRenderSummary.textContent,'Readbacks 49-50 of 50, newest first');
  assert.deepEqual(loaded(),[2,1]);assert.equal(context.elements.signalRenderList.querySelectorAll('img').length,2);
  assert.deepEqual(pager().map(button=>button.disabled),[false,true]);
  assert.equal(context.sandbox.document.activeElement?.textContent,'Newer','Focus stays on a page control that can still be pressed');
  pager()[0].click();await canvasSettled(context);assert.equal(context.elements.signalRenderSummary.textContent,'Readbacks 25-48 of 50, newest first');
  context.events(artifacts.slice(0,10));context.render();await canvasSettled(context);
  assert.equal(context.state.canvasGalleryPage,0);assert.equal(context.elements.signalRenderSummary.textContent,'10 canvas readbacks');assert.equal(pager().length,0);
  canvasOwnershipReceipt.push({test:'gallery_pages_every_readback_and_releases_other_pages',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  const old=await canvasArtifact('1'),other=await canvasArtifact('2'),replacement=await canvasArtifact('1',canvasText,'2');
  const held=[],signals=[];let catalog=[old,other],reads=0,cancelled=0,lateBodyReads=0;
  const context=canvasContext({fetch:async(url,options)=>{
    if(url.startsWith('/api/artifacts?'))return Response.json({count:catalog.length,artifacts:catalog});
    reads++;signals.push(options.signal);const pending=ownedDeferred();held.push(pending);return pending.promise;
  }});
  context.events(catalog);await context.api.refreshArtifacts();assert.equal(reads,2);const stale=[...context.state.artifacts];
  context.events([replacement]);catalog=[replacement];await context.api.refreshArtifacts();
  assert(signals.every(signal=>signal.aborted));assert.equal(reads,2,'Retired noncooperative reads still occupy the two slots');
  assert.equal(context.elements.signalRenderList.querySelectorAll('img').length,0);
  held[0].resolve({ok:true,body:{cancel:async()=>{cancelled++;},getReader(){lateBodyReads++;throw Error('Stale body read');}}});
  held[1].resolve({ok:true,body:{cancel:async()=>{cancelled++;},getReader(){lateBodyReads++;throw Error('Stale body read');}}});
  for(let attempt=0;attempt<100&&reads<3;attempt++)await new Promise(resolve=>setTimeout(resolve,1));
  assert.equal(reads,3);assert.equal(cancelled,2);assert.equal(lateBodyReads,0);assert(stale.every(artifact=>artifact.content===undefined));
  held[2].resolve(new Response(canvasText));await canvasSettled(context);assert.equal(context.state.artifacts[0].session_id,'2');
  assert.equal(context.state.artifacts[0].content,canvasText);
  canvasOwnershipReceipt.push({test:'catalog_session_replacement_late_headers_keep_read_credit',status:'passed',staleBodyReads:lateBodyReads,cancelledResponses:cancelled,...canvasAccounting(context)});
}
{
  const artifact=await canvasArtifact('1');let status=200,reads=0,failContent=true;
  const context=canvasContext({fetch:async url=>url.startsWith('/api/artifacts?')
    ? new Response(JSON.stringify({count:1,artifacts:[artifact]}),{status,headers:{ETag:'"canvas"'}})
    : (reads++,new Response(failContent?'wrong bytes':canvasText))});
  context.events([artifact]);await context.api.refreshArtifacts();await canvasSettled(context);
  assert.equal(reads,1);assert.match(context.state.artifacts[0].loadError,/byte size/);
  for(let repeat=0;repeat<3;repeat++)await context.api.refreshArtifacts();await canvasSettled(context);assert.equal(reads,1);
  failContent=false;context.elements.signalRenderList.querySelector('button').click();await canvasSettled(context);assert.equal(reads,2);
  const image=context.elements.signalRenderList.querySelector('img');assert(image);
  status=503;await context.api.refreshArtifacts();assert.equal(context.state.artifactEtag,null);assert.equal(canvasAccounting(context).loaded,0);
  assert.equal(context.state.artifacts.length,1);assert(!image.getAttribute('src'));assert.match(context.elements.signalRenderList.textContent,/catalog is unavailable/);
  status=200;await context.api.refreshArtifacts();await canvasSettled(context);assert.equal(reads,3,'An unchanged recovered catalog restores the visible gallery');
  assert.equal(context.state.artifacts[0].content,canvasText);
  canvasOwnershipReceipt.push({test:'explicit_retry_catalog_error_cleanup_same_catalog_recovery',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  const source=await ownedArtifact('50');source.content='const a = 1;';
  const one=await canvasArtifact('1'),two=await canvasArtifact('2');const held=[],signals=[];let reads=0;
  const context=canvasContext({state:{artifacts:[source,one,two]},fetch:async(url,options)=>{
    reads++;signals.push(options.signal);
    if(reads>2)return new Response(canvasText);
    return new Response(new ReadableStream({start(controller){held.push(controller);},cancel(){}}));
  }});
  const sourceKey=context.api.sourceIdentity(source)+'|verified';const result={original_source:'const a = 1;'};
  context.state.deobfuscationCache.set(sourceKey,result);
  context.events([one,two]);context.render();await new Promise(resolve=>setImmediate(resolve));assert.equal(reads,2);
  context.api.showScreen('other',{classList:{contains:()=>true}});await canvasSettled(context);
  assert(signals.every(signal=>signal.aborted));assert.equal(canvasAccounting(context).loaded,0);
  assert.equal(source.content,'const a = 1;');assert.equal(context.state.deobfuscationCache.get(sourceKey),result);
  context.screen.hidden=false;context.render();await canvasSettled(context);assert.equal(reads,4);
  const detached=[...context.elements.signalRenderList.querySelectorAll('img')];assert.equal(detached.length,2);
  context.events([]);context.render();assert.equal(canvasAccounting(context).loaded,0);assert(detached.every(image=>!image.src));
  assert.match(context.elements.signalRenderList.textContent,/No Canvas readback/);
  canvasOwnershipReceipt.push({test:'body_abort_reopen_empty_scope_preserves_source_analysis',status:'passed',abortedReads:2,contentReads:reads,...canvasAccounting(context)});
}
{
  const artifacts=await Promise.all(['1','2','3'].map(id=>canvasArtifact(id)));const held=[],timers=new Map();let sequence=0,reads=0,cancelled=0;
  const context=canvasContext({state:{artifacts},
    setTimeout(callback,delay){const id=++sequence;timers.set(id,{callback,delay});return id;},clearTimeout(id){timers.delete(id);},
    fetch:async()=>{reads++;if(reads>2)return new Response(canvasText);const pending=ownedDeferred();held.push(pending);return pending.promise;}});
  context.events(artifacts);context.render();assert.equal(reads,2);assert.equal(timers.size,0,'A preview read has no deadline');
  assert.match(context.elements.signalRenderList.textContent,/Reading the retained Canvas preview · 0\u00a0bytes of /);
  const stops=context.elements.signalRenderList.querySelectorAll('button').filter(button=>button.textContent==='Stop');assert.equal(stops.length,2);
  for(const stop of stops)stop.click();
  assert.equal(reads,2);assert.equal(context.state.canvasPreviewReads.size,2);
  assert.equal(artifacts.filter(artifact=>/stopped/.test(artifact.loadError)).length,2);
  for(const pending of held)pending.resolve({body:{cancel:async()=>{cancelled++;}},ok:true});
  await canvasSettled(context);assert.equal(cancelled,2);assert.equal(reads,3);assert.equal(canvasAccounting(context).loaded,1);
  context.render();await canvasSettled(context);assert.equal(reads,3,'Stopped previews require explicit retry');
  assert.equal(timers.size,0);
  canvasOwnershipReceipt.push({test:'stop_keeps_noncooperative_fetch_credit_and_reason',status:'passed',lateHeadersCancelled:cancelled,contentReads:reads,...canvasAccounting(context)});
}
{
  const oversized={...await canvasArtifact('1'),byte_size:0},invalid=await canvasArtifact('2','invalid image'),wrongHash={...await canvasArtifact('3'),sha256:'b'.repeat(64)};
  const artifacts=[oversized,invalid,wrongHash];let reads=0;
  const context=canvasContext({state:{artifacts},fetch:async url=>{reads++;return new Response(url.includes('/2/')?'invalid image':canvasText);}});
  context.events(artifacts);context.render();await canvasSettled(context);assert.equal(reads,2);assert.equal(canvasAccounting(context).loaded,0);
  assert.match(oversized.canvasPreviewNotice,/invalid size/);assert.match(invalid.loadError,/image data URL validator/);assert.match(wrongHash.loadError,/SHA-256/);
  for(let repeat=0;repeat<5;repeat++)context.render();await canvasSettled(context);assert.equal(reads,2);
  context.sandbox.fetch=async()=>Response.json({count:0,artifacts:[]});await context.api.refreshArtifacts();
  assert.equal(context.state.artifacts.length,0);assert.equal(context.state.canvasPreviewOwners.size,0);assert.equal(context.elements.signalRenderList.children.length,0);
  canvasOwnershipReceipt.push({test:'oversize_invalid_hash_admission_and_empty_live_catalog',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
// Cancellation itself is an owned operation. A producer may settle a read or
// return error/stale headers while keeping body/reader cancellation pending.
for(const boundary of ['error-headers','reader-error']) {
  const original=await canvasArtifact('1'),artifacts=Array.from({length:24},(_,index)=>({...original,artifact_id:String(index+1),creator_event_id:String(index+1)}));
  const pending=[];let reads=0,active=0,maximum=0;
  const context=canvasContext({state:{artifacts},fetch:async()=>{
    reads++;
    const cancel=()=>{const held=ownedDeferred();pending.push(held);active++;maximum=Math.max(maximum,active);return held.promise.finally(()=>{active--;});};
    return boundary==='error-headers'?{ok:false,status:503,body:{cancel}}
      :{ok:true,headers:new Headers(),body:{getReader:()=>({read:async()=>({done:false,value:'not a byte chunk'}),cancel,releaseLock(){}})}};
  }});
  context.events(artifacts);context.render();await new Promise(resolve=>setImmediate(resolve));
  assert.equal(reads,2);assert.equal(active,2);assert.equal(context.state.canvasPreviewReads.size,2);
  assert.equal(artifacts.filter(artifact=>artifact.loadError).length,2,'Failure is visible without waiting for cancellation');
  assert.equal(context.elements.signalRenderList.querySelectorAll('button').length,2);
  for(let repeat=0;repeat<10;repeat++)context.render();await new Promise(resolve=>setImmediate(resolve));assert.equal(reads,2);
  for(let wave=0;wave<24;wave++) {
    pending.splice(0).forEach((held,index)=>held.resolve(index%2?Promise.reject(new Error('Cancellation rejected')):undefined));
    await new Promise(resolve=>setImmediate(resolve));assert(active<=2);canvasAccounting(context);
    if(reads===24&&active===0&&context.state.canvasPreviewReads.size===0)break;
  }
  assert.equal(reads,24);assert.equal(active,0);assert.equal(context.state.canvasPreviewReads.size,0);assert.equal(maximum,2);
  context.render();await canvasSettled(context);assert.equal(reads,24,'Failed owners cannot cause cancellation/retry churn');
  canvasOwnershipReceipt.push({test:`${boundary}_credit_includes_pending_and_rejected_cancellation`,status:'passed',fetchesBeforeCancellationSettlement:2,maxPendingCancellations:maximum,contentReads:reads});
}
for(const boundary of ['stale-headers','reader-abort']) {
  const old=await Promise.all(['1','2'].map(id=>canvasArtifact(id))),newer=await Promise.all(['1','2'].map(id=>canvasArtifact(id,canvasText,'2')));
  const headers=[],bodyReads=[],cancellations=[];let reads=0,cancelled=0;
  const context=canvasContext({state:{artifacts:old},fetch:async()=>{
    reads++;if(reads>2)return new Response(canvasText);
    const cancel=()=>{cancelled++;const held=ownedDeferred();cancellations.push(held);return held.promise;};
    if(boundary==='stale-headers'){const held=ownedDeferred();headers.push({held,response:{ok:true,body:{cancel}}});return held.promise;}
    const held=ownedDeferred();bodyReads.push(held);
    return {ok:true,headers:new Headers(),body:{getReader:()=>({read:()=>held.promise,cancel,releaseLock(){}})}};
  }});
  context.events(old);context.render();await new Promise(resolve=>setImmediate(resolve));assert.equal(reads,2);
  context.api.showScreen('other',{classList:{contains:()=>true}});
  context.state.artifacts=newer;context.events(newer);context.screen.hidden=false;context.render();
  for(const {held,response} of headers)held.resolve(response);
  for(const held of bodyReads)held.resolve({done:true});
  await new Promise(resolve=>setImmediate(resolve));assert.equal(cancelled,2);assert.equal(reads,2);assert.equal(context.state.canvasPreviewReads.size,2);
  for(let repeat=0;repeat<10;repeat++){context.api.showScreen('other',{classList:{contains:()=>true}});context.screen.hidden=false;context.render();}
  assert.equal(reads,2);assert(old.every(artifact=>artifact.content===undefined));assert(newer.every(artifact=>artifact.content===undefined));
  cancellations.forEach(held=>held.resolve());await canvasSettled(context);assert.equal(reads,4);
  assert(newer.every(artifact=>artifact.content===canvasText));assert(old.every(artifact=>artifact.content===undefined));
  canvasOwnershipReceipt.push({test:`${boundary}_holds_cancellation_credit_across_replacement_and_reopen`,status:'passed',fetchesBeforeCancellationSettlement:2,retiredOwners:2,contentReads:reads,...canvasAccounting(context)});
}
{
  const artifact=await canvasArtifact('1'),held=ownedDeferred();let reads=0;
  const context=canvasContext({state:{artifacts:[artifact]},fetch:async()=>++reads===1?{ok:false,status:503,body:{cancel:()=>held.promise}}:new Response(canvasText)});
  context.events([artifact]);context.render();await new Promise(resolve=>setImmediate(resolve));assert.match(artifact.loadError,/503/);
  context.elements.signalRenderList.querySelector('button').click();await new Promise(resolve=>setImmediate(resolve));assert.equal(reads,1);
  assert.equal(context.state.canvasPreviewReads.size,1);held.resolve();await canvasSettled(context);
  assert.equal(reads,2);assert.equal(artifact.content,canvasText);assert.equal(artifact.loadError,null);
  canvasOwnershipReceipt.push({test:'explicit_retry_waits_for_prior_cancellation_credit',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  const artifact=await ownedArtifact('1'),held=ownedDeferred();let cancelled=0;
  const context=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},fetch:async()=>({ok:false,status:503,body:{cancel(){cancelled++;return held.promise;}}})});
  await context.api.loadArtifactContent(artifact);assert.equal(cancelled,1);assert.match(artifact.loadError,/503/);
  assert.equal(artifact.loading,false);assert.equal(context.state.canvasPreviewReads,undefined);held.resolve();
  canvasOwnershipReceipt.push({test:'non_canvas_sources_keep_nonblocking_cancellation_behavior',status:'passed'});
}
{
  const artifact=await canvasArtifact('1'),cleanup=ownedDeferred(),newHeaders=ownedDeferred();let reads=0;
  const context=canvasContext({state:{artifacts:[artifact]},fetch:async()=>++reads===1?{ok:false,status:503,body:{cancel:()=>cleanup.promise}}:newHeaders.promise});
  context.events([artifact]);context.render();await new Promise(resolve=>setImmediate(resolve));
  context.api.showScreen('other',{classList:{contains:()=>true}});context.screen.hidden=false;context.render();
  context.elements.signalRenderList.querySelector('button').click();await new Promise(resolve=>setImmediate(resolve));
  assert.equal(reads,2);assert.equal(context.state.canvasPreviewReads.size,2);const controller=artifact.controller;
  assert(controller&&!controller.signal.aborted);cleanup.resolve();await new Promise(resolve=>setImmediate(resolve));
  assert.equal(artifact.controller,controller);assert.equal(artifact.loading,true);assert.equal(artifact.loadError,null);
  newHeaders.resolve(new Response(canvasText));await canvasSettled(context);assert.equal(artifact.content,canvasText);assert.equal(artifact.loadError,null);
  canvasOwnershipReceipt.push({test:'retired_cancellation_cannot_clear_reopened_same_artifact_owner',status:'passed',contentReads:reads,...canvasAccounting(context)});
}
{
  const artifact=await canvasArtifact('1'),cleanup=ownedDeferred();let renders=0,settled=false;
  const context=canvasContext({state:{artifacts:[artifact]},renderFingerprintActivity(){renders++;throw new Error('Fixture render failed');},
    fetch:async()=>({ok:false,status:503,body:{cancel:()=>cleanup.promise}})});
  const owner={artifact,identity:context.api.sourceIdentity(artifact)};context.state.canvasPreviewOwners=new Map([[owner.identity,owner]]);
  const result=context.api.loadArtifactContent(artifact,{canvasOwner:owner}).then(()=>{settled=true;return null;},error=>{settled=true;return error;});
  await new Promise(resolve=>setImmediate(resolve));assert.equal(renders,1);assert.equal(settled,false,'A render exception cannot skip owned cancellation settlement');
  cleanup.resolve();assert.match((await result).message,/Fixture render failed/);assert.equal(settled,true);assert.match(artifact.loadError,/503/);
  canvasOwnershipReceipt.push({test:'render_exception_cannot_release_pending_cancellation',status:'passed'});
}
// Fixtures only rewrite headers/chunks around a one-pixel PNG. They never
// inflate data or ask a browser to decode the oversized declared dimensions.
function canvasPngChunk(type,data=Buffer.alloc(0)) {
  const bytes=Buffer.concat([Buffer.from(type),data]);let crc=0xffffffff;
  for(const byte of bytes){crc^=byte;for(let bit=0;bit<8;bit++)crc=(crc>>>1)^((crc&1)?0xedb88320:0);}
  const chunk=Buffer.alloc(data.length+12);chunk.writeUInt32BE(data.length);bytes.copy(chunk,4);chunk.writeUInt32BE((crc^0xffffffff)>>>0,data.length+8);return chunk;
}
function canvasPngFixture({width=1,height=1,depth=8,color=6,compression=0,filter=0,interlace=0,before=[],after=[],idat,tail=Buffer.alloc(0)}={}) {
  const original=Buffer.from(canvasText.split(',')[1],'base64'),header=Buffer.alloc(13),idatOffset=original.indexOf(Buffer.from('IDAT'));
  header.writeUInt32BE(width);header.writeUInt32BE(height,4);header.set([depth,color,compression,filter,interlace],8);
  return Buffer.concat([original.subarray(0,8),canvasPngChunk('IHDR',header),...before,
    ...(idat??[canvasPngChunk('IDAT',original.subarray(idatOffset+4,idatOffset+4+original.readUInt32BE(idatOffset-4)))]),...after,canvasPngChunk('IEND'),tail]);
}
const canvasPngUrl=bytes=>'data:image/png;base64,'+bytes.toString('base64');
{
  const inspect=canvasProductionRules.inspectCanvasPng,valid=canvasPngFixture();
  assert.deepEqual({...inspect(canvasText)},{width:1,height:1,pixels:1});
  for(const options of [{width:4096,height:1024},{width:1024,height:4096},{width:2048,height:2048},{color:2}]) {
    const admitted=inspect(canvasPngUrl(canvasPngFixture(options)));assert.equal(admitted.reason,undefined,JSON.stringify(options));
    assert.equal(admitted.pixels,(options.width??1)*(options.height??1));
  }
  const sRGB=canvasPngChunk('sRGB',Buffer.from([0])),sBIT=canvasPngChunk('sBIT',Buffer.from([8,8,8,8])),pHYs=canvasPngChunk('pHYs',Buffer.from([0,0,14,196,0,0,14,196,1]));
  assert.equal(inspect(canvasPngUrl(canvasPngFixture({before:[sRGB,sBIT,pHYs]}))).reason,undefined);
  assert.equal(inspect(canvasPngUrl(canvasPngFixture({color:2,before:[canvasPngChunk('sBIT',Buffer.from([8,8,8]))]}))).reason,undefined);
  const negatives=[
    ['zero-width',{width:0},/axis/],['zero-height',{height:0},/axis/],['wide',{width:4097},/axis/],['tall',{height:4097},/axis/],
    ['huge',{width:0xffffffff,height:0xffffffff},/axis/],['pixel-product',{width:2049,height:2048},/4 Mi-pixel/],
    ['16-bit',{depth:16},/8-bit/],['palette',{color:3},/RGB/],['greyscale',{color:0},/RGB/],
    ['interlaced',{interlace:1},/non-interlaced/],['compression',{compression:1},/compression/],['filter',{filter:1},/filtering/],
    ['animation-control',{before:[canvasPngChunk('acTL',Buffer.alloc(8))]},/Animated/],
    ['animation-frame',{after:[canvasPngChunk('fcTL',Buffer.alloc(26))]},/Animated/],
    ['animation-data',{after:[canvasPngChunk('fdAT',Buffer.alloc(4))]},/Animated/],
    ['embedded-profile',{before:[canvasPngChunk('iCCP',Buffer.from('x\0\0'))]},/unsupported/],
    ['compressed-text',{before:[canvasPngChunk('zTXt')]},/unsupported/],['unknown-critical',{before:[canvasPngChunk('ABCD')]},/unsupported/],
    ['palette-chunk',{before:[canvasPngChunk('PLTE',Buffer.alloc(3))]},/unsupported/],
    ['duplicate-header',{before:[valid.subarray(8,33)]},/duplicate/],['empty-idat',{idat:[canvasPngChunk('IDAT')]},/incomplete/],
    ['missing-idat',{idat:[]},/incomplete/],['trailing-byte',{tail:Buffer.from([0])},/trailing/],
    ['duplicate-end',{tail:canvasPngChunk('IEND')},/trailing/],['early-end',{before:[canvasPngChunk('IEND')]},/incomplete/],
    ['sbit-length',{before:[canvasPngChunk('sBIT',Buffer.from([8,8,8]))]},/metadata/],['sbit-zero',{before:[canvasPngChunk('sBIT',Buffer.from([0,8,8,8]))]},/metadata/],
    ['sbit-large',{before:[canvasPngChunk('sBIT',Buffer.from([9,8,8,8]))]},/metadata/],['sbit-duplicate',{before:[sBIT,sBIT]},/duplicated/],
    ['srgb-length',{before:[canvasPngChunk('sRGB')]},/metadata/],['srgb-value',{before:[canvasPngChunk('sRGB',Buffer.from([4]))]},/metadata/],
    ['phys-length',{before:[canvasPngChunk('pHYs')]},/metadata/],['phys-unit',{before:[canvasPngChunk('pHYs',Buffer.from([0,0,0,0,0,0,0,0,2]))]},/metadata/],
    ['duplicate-metadata',{before:[sRGB,sRGB]},/duplicated/],['nonconsecutive-idat',{idat:[canvasPngChunk('IDAT',Buffer.from([1])),sRGB,canvasPngChunk('IDAT',Buffer.from([2]))]},/follows/],
    ['reserved-bit',{before:[canvasPngChunk('abca')]},/type/],['nonletter',{before:[canvasPngChunk('ab1D')]},/type/],
    ['chunk-count',{idat:Array.from({length:255},()=>canvasPngChunk('IDAT',Buffer.from([1])))},/256-chunk/],
  ];
  for(const [name,options,reason] of negatives)assert.match(inspect(canvasPngUrl(canvasPngFixture(options))).reason,reason,name);
  for(const index of [12,20,32,45,57,69]){const broken=Buffer.from(valid);broken[index]^=1;assert(inspect(canvasPngUrl(broken)).reason,`CRC/type mutation ${index}`);}
  for(let length=0;length<valid.length;length++)assert(inspect(canvasPngUrl(valid.subarray(0,length))).reason,`truncated ${length}`);
  const hugeLength=Buffer.from(valid);hugeLength.writeUInt32BE(0xffffffff,8);assert.match(inspect(canvasPngUrl(hugeLength)).reason,/length/);
  const nonHeader=Buffer.concat([valid.subarray(0,8),canvasPngChunk('IDAT',Buffer.from([1]))]);assert.match(inspect(canvasPngUrl(nonHeader)).reason,/IHDR/);
  const canonical=canvasPngUrl(valid);
  for(const text of [canonical+'\n',canonical.replace('base64,','base64, '),canonical.replace(/==$/,'='),canonical.replace(/==$/,'A==='),canonical.replace('ggg==','ggh==')])assert(inspect(text).reason,'Malformed/noncanonical base64');
  for(const mime of ['jpeg','webp','gif','svg+xml','avif','apng'])assert.match(inspect(canvasText.replace('image/png',`image/${mime}`)).reason,/only static PNG/);
  canvasOwnershipReceipt.push({test:'bounded_png_header_crc_chunk_profile_and_base64_negatives',status:'passed',negativeProfiles:negatives.length,truncatedBoundaries:valid.length,noInflation:true});
}
{
  const fixtures=[
    ['oversized',canvasPngUrl(canvasPngFixture({width:100000,height:100000})),/4096-pixel/],
    ['pixels',canvasPngUrl(canvasPngFixture({width:4096,height:4096})),/4 Mi-pixel/],
    ['animated',canvasPngUrl(canvasPngFixture({after:[canvasPngChunk('acTL',Buffer.alloc(8))]})),/Animated/],
    ['profile',canvasPngUrl(canvasPngFixture({before:[canvasPngChunk('iCCP')]})),/unsupported/],
    ...['jpeg','webp','gif','svg+xml','avif','apng'].map(mime=>[mime,canvasText.replace('image/png',`image/${mime}`),/only static PNG/]),
  ];
  for(const [name,text,reason] of fixtures) {
    const artifact=await canvasArtifact('1',text);let reads=0;
    const c=canvasContext({state:{artifacts:[artifact]},fetch:async()=>{reads++;return new Response(text);}});
    c.events([artifact]);c.render();await canvasSettled(c);
    assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,0,name);assert.equal(c.sourceAssignments.length,0,name);
    assert.match(c.elements.signalRenderList.textContent,reason,name);assert.equal(artifact.content,text,'Retained exact bytes are unchanged');
    assert.match(c.elements.signalRenderList.textContent,/Sensitive Canvas output was captured locally/,'Unsupported preview does not erase capture provenance');
    for(let refresh=0;refresh<20;refresh++)c.render();await canvasSettled(c);assert.equal(reads,1,'No refusal/refetch churn');
    c.api.showScreen('other',{classList:{contains:()=>true}});assert.equal(artifact.content,undefined);
  }
  canvasOwnershipReceipt.push({test:'unsupported_and_oversized_never_assign_src_original_bytes_preserved',status:'passed',cases:fixtures.length});
}
{
  const text=canvasPngUrl(canvasPngFixture({width:2048,height:2048}));
  const artifacts=await Promise.all(Array.from({length:6},(_,i)=>canvasArtifact(String(i+1),text)));
  const c=canvasContext({state:{artifacts},fetch:async()=>new Response(text)});let maxPixels=0;
  c.sandbox.document.createElement=(original=>tag=>{
    const node=original(tag);if(tag==='img')Object.defineProperty(node,'src',{set(value){
      const owner=[...c.state.canvasPreviewOwners.values()].find(owner=>owner.image===node);assert(owner?.mounted&&owner.imageInfo);
      const active=c.sourceAssignments.filter(image=>image.getAttribute('src')).length;maxPixels=Math.max(maxPixels,(active+1)*4*1024*1024);assert(maxPixels<=16*1024*1024);
      c.sourceAssignments.push(node);node.setAttribute('src',value);
    },get(){return node.getAttribute('src')??'';}});return node;
  })(c.sandbox.document.createElement);
  c.events(artifacts);c.render();await canvasSettled(c);
  assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,4);assert.equal(maxPixels,16*1024*1024);
  assert.deepEqual([...c.state.canvasPreviewOwners.values()].filter(owner=>owner.mounted).map(owner=>owner.artifact.artifact_id),['6','5','4','3']);
  assert.match(c.elements.signalRenderList.textContent,/16 Mi-pixel/);
  const oldImages=[...c.elements.signalRenderList.querySelectorAll('img')];
  for(let i=0;i<10;i++)c.render();assert(oldImages.every(image=>image.src));
  assert.deepEqual(c.elements.signalRenderList.querySelectorAll('img'),oldImages,'Unchanged refresh keeps admitted image nodes without overlapping source allocation');
  assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,4);
  c.events(artifacts.slice(0,2));c.render();assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,2);
  assert(artifacts.slice(2).every(artifact=>artifact.content===undefined));
  c.state.signalView='activity';c.render();assert(c.sourceAssignments.every(image=>!image.src));
  canvasOwnershipReceipt.push({test:'aggregate_newest_priority_never_overlaps_old_and_new_sources',status:'passed',maxMountedDeclaredPixels:maxPixels});
}
{
  const artifact=await canvasArtifact('1'),c=canvasContext({state:{artifacts:[artifact]},fetch:async()=>new Response(canvasText)});
  c.events([artifact]);c.render();await canvasSettled(c);
  assert.match(c.elements.signalRenderList.textContent,/Sensitive Canvas output was captured locally/);
  const oldImage=c.elements.signalRenderList.querySelector('img'),owner=c.state.canvasPreviewOwners.values().next().value;
  const pressedSummary=c.elements.signalRenderList.querySelector('summary'),details=pressedSummary.parentNode;
  details.open=true;pressedSummary.focus();
  const sourceCount=c.sourceAssignments.length;
  for(let refresh=0;refresh<200;refresh++)c.render();
  assert.equal(c.elements.signalRenderList.querySelector('summary'),pressedSummary,'Unchanged refresh must retain the pressed native summary until pointer release');
  assert.equal(c.sandbox.document.activeElement,pressedSummary);assert.equal(details.open,true);
  assert.equal(c.sourceAssignments.length,sourceCount,'Unchanged refresh does not reassign image src');
  // The production reader refuses a second write while the verified text is
  // present. Replaced source objects and catalog failure are tested separately.
  c.sandbox.fetch=async()=>{throw new Error('Verified Canvas text must not be fetched or mutated in place');};
  await c.api.loadArtifactContent(artifact,{canvasOwner:owner});assert.equal(artifact.content,canvasText);
  c.state.canvasImageCaptureEnabled=false;c.render();
  assert.notEqual(c.elements.signalRenderList.querySelector('summary'),pressedSummary,'Changed visible input invalidates render cache');
  assert.equal(c.elements.signalRenderList.querySelector('details').open,true,'Genuine update preserves expanded disclosure');
  assert.equal(c.sandbox.document.activeElement,c.elements.signalRenderList.querySelector('summary'),'Genuine update restores disclosure focus');
  c.sandbox.fetch=async()=>new Response(canvasText);
  const currentImage=c.elements.signalRenderList.querySelector('img');
  for(const fail of oldImage.listeners.get('error'))fail();assert.equal(owner.imageError,undefined,'Detached error cannot poison current render');
  for(const fail of currentImage.listeners.get('error'))fail();assert.match(owner.imageError,/could not decode/);
  assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,0);assert.equal(artifact.content,canvasText);
  for(let i=0;i<5;i++)c.render();assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,0);
  c.api.showScreen('other',{classList:{contains:()=>true}});c.screen.hidden=false;c.render();await canvasSettled(c);
  const replacement=c.state.canvasPreviewOwners.values().next().value;assert.notEqual(replacement,owner);assert(replacement.image);
  for(const fail of currentImage.listeners.get('error'))fail();assert.equal(replacement.imageError,undefined,'Old owner error cannot poison reopened owner');
  const forged=c.api.canvasPreview({artifact:{...artifact},dataUrl:canvasText,calls:[],demo:false},'forged','forged',true);
  assert.equal(forged.querySelectorAll('img').length,0,'Copied descriptors cannot reuse owner admission');
  const absent=canvasContext();absent.events([artifact]);absent.render();assert.match(absent.elements.signalRenderList.textContent,/Operation metadata remains available/);
  canvasOwnershipReceipt.push({test:'decoder_error_visible_retained_bytes_stale_dom_and_owner_events_ignored',status:'passed'});
}
{
  const artifact=await canvasArtifact('1'),c=canvasContext({state:{artifacts:[artifact]},fetch:async()=>new Response(canvasText)});
  c.events([artifact]);c.render();await canvasSettled(c);
  const original=c.elements.signalRenderList.querySelector('summary'),oldImage=c.elements.signalRenderList.querySelector('img');
  const originalCaptures=c.sandbox.canvasRenderCaptures;
  c.sandbox.canvasRenderCaptures=events=>originalCaptures(events).map(capture=>({...capture,calls:[{name:'fillRect',arguments:[],observedOnly:true}]}));
  c.render();assert.notEqual(c.elements.signalRenderList.querySelector('summary'),original,'Changed calls replace stale cards');assert.equal(oldImage.src,'');
  const currentImage=c.elements.signalRenderList.querySelector('img');
  c.state.artifactReceiverError='Catalog unavailable';c.render();
  assert.equal(currentImage.src,'');assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,0);
  assert.equal(c.state.canvasPreviewOwners.size,0,'Catalog error retires every owner');
  c.state.artifactReceiverError=null;
  const replacement=await canvasArtifact('1',canvasText,'2');c.state.artifacts=[replacement];c.events([replacement]);c.render();await canvasSettled(c);
  assert.notEqual(c.elements.signalRenderList.querySelector('summary'),original,'New session cannot reuse old disclosure');
  assert(c.elements.signalRenderList.querySelector('img'));
  c.events([]);c.render();assert.equal(c.elements.signalRenderList.querySelectorAll('img').length,0);assert.equal(c.state.canvasPreviewOwners.size,0);
  canvasOwnershipReceipt.push({test:'unchanged_pressed_summary_and_image_stability_changed_inputs_catalog_failure_and_scope_invalidation',status:'passed',unchangedRefreshes:200});
}
console.log('PASS Canvas PNG admission before img.src: declared axes/per-image/gallery pixels, narrow static RGB/RGBA8 profile, CRC/chunk/base64 validation, no inflation, exact owners and stale decoder-error protection (not decoder-memory or rendered QA)');

console.log('PASS Canvas gallery ownership: hidden/visible 480-entry growth, 24-readback pages of every readback with Newer/Older focus, 3 MiB previews past the former caps, two unsettled reads, Stop with no deadline, no churn, scope/navigation/DOM cleanup, session replacement, stale headers and explicit retry (no image decoding or RSS claim)');
if(process.env.REB_CANVAS_OWNERSHIP_RECEIPT)await writeFile(process.env.REB_CANVAS_OWNERSHIP_RECEIPT,JSON.stringify({scope:'Production-function and DOM ownership accounting, not image decoding or process RSS',results:canvasOwnershipReceipt},null,2));

if (process.env.REB_SOURCE_OWNERSHIP_RECEIPT) await writeFile(process.env.REB_SOURCE_OWNERSHIP_RECEIPT, JSON.stringify({scope:'Production-function and DOM fixtures; not rendered acceptance',results:sourceOwnershipReceipt},null,2));

export {canvasArtifact, canvasPngChunk, canvasPngFixture, canvasPngUrl};
