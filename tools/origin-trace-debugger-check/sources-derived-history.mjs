// Sources derived (changed-span) views, shared Back/Forward history and the
// optional loopback backend run. Its second PASS line also covers
// sources-ownership.mjs. Holds the loader-promise observer reused later.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {appSection, root, sourceFactsUI} from './harness.mjs';
import {wasmReport} from './console-wasm-models.mjs';
import {ownedArtifact, ownedContext, ownedDeferred, ownedPayload, ownershipFunctionNames, ownershipHash, sourceOwnershipReceipt, sourceProductionFunction, sourceReviewDOM} from './sources-ownership.mjs';

// Changed-span inspection uses production admission, controller and DOM code.
// These fixtures never execute analyzed JavaScript and are not rendered QA.
function ownedDerivedPayload(source, original, replacements) {
  const payload=ownedPayload(source,original), segments=[];let cursor=0,derived='';
  const append=(kind,start,end,text)=>{const begin=Buffer.byteLength(derived);derived+=text;segments.push({kind,original_start:Buffer.byteLength(original.slice(0,start)),original_end:Buffer.byteLength(original.slice(0,end)),derived_start:begin,derived_end:Buffer.byteLength(derived)});};
  for(const [before,after] of replacements){const start=original.indexOf(before,cursor);assert(start>=cursor);if(start>cursor)append('verbatim',cursor,start,original.slice(cursor,start));append('replacement',start,start+before.length,after);cursor=start+before.length;}
  if(cursor<original.length)append('verbatim',cursor,original.length,original.slice(cursor));
  payload.representation={text:derived,offset_unit:'utf-8-byte',segments,truncated:false};
  payload.analysis.representation={status:'derived',derived_bytes:Buffer.byteLength(derived),segment_count:segments.length,truncated:false,transformations:replacements.map((_,index)=>({id:`fixture-family-${index}`,kind:'rewrite',count:1,detail:'Authored aggregate fixture; no per-change rule.'}))};
  return payload;
}
{
  const original='\ufeffconst 雪="😀";'+Array.from({length:7},(_,i)=>`const v${i}=1+${i};`).join('');
  const artifact=await ownedArtifact('inspector',original);artifact.content=original;
  let payload=ownedDerivedPayload(artifact,original,Array.from({length:7},(_,i)=>[`1+${i}`,`(${i+1})`]));
  payload.analysis.omissions=['Generic unsupported operations remain unresolved.'];
  payload.analysis.classification={label:'minified',confidence:95,evidence:[{id:'fixture-signal',detail:'Heuristic fixture signal'}]};
  payload.analysis.string_tables=Array.from({length:5},(_,i)=>({kind:`table-${i+1}`,offset:0,entry_count:8,encodings:['literal'],decoded_preview:'<script>inert</script>'}));
  const {document,elements}=sourceReviewDOM();let api;
  const ctx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id,sourceDeobfuscated:true},document,elements,
    formatByteSize:value=>`${value} bytes`,renderSources(){api?.renderDeobfuscationReport(api.selectedSource());},fetch:async()=>Response.json(payload)});api=ctx.api;
  await api.loadDeobfuscation(api.selectedSource());const source=api.selectedSource(),key=api.deobfuscationKey(source),good=ctx.state.deobfuscationCache.get(key),report=elements.deobfuscationReport;
  assert.equal(ctx.state.deobfuscationRequests.get(key).status,'ready');
  assert.equal(good.sourceInspection.changes.length,7);assert.equal(good.sourceInspection.changes[0].original_start,original.indexOf('1+0'));
  assert.match(report.textContent,/7 changed spans/);assert.match(report.textContent,/7 reported rewrites/);assert(!report.textContent.includes('confidence 95'));
  assert.match(report.textContent,/Recovered tables \(5\)/);assert(report.textContent.includes('table-4'));assert(!report.textContent.includes('table-5'));
  assert.equal(report.querySelectorAll('script').length,0);assert(report.textContent.includes('<script>inert</script>'));
  const control=key=>report.querySelectorAll('[data-deob-control]').find(node=>node.dataset.deobControl===key);
  const click=async key=>{const node=control(key);assert(node && !node.disabled,key);node.focus();await node.listeners.click[0]();};
  const originalNode=report.querySelectorAll('pre')[0];originalNode.scrollLeft=77;report.scrollTop=43;originalNode.focus();
  api.renderDeobfuscationReport(api.selectedSource());assert.equal(report.querySelectorAll('pre')[0],originalNode);assert.equal(originalNode.scrollLeft,77);assert.equal(document.activeElement,originalNode);
  const tables=report.querySelectorAll('details').find(node=>node.querySelector('summary').textContent.startsWith('Recovered tables'));
  tables.open=true;await click('tables-next'); // Native toggle delivery may still be queued.
  assert(report.textContent.includes('table-5'));assert(!report.textContent.includes('table-1'));
  assert.equal(report.querySelectorAll('details').find(node=>node.querySelector('summary').textContent.startsWith('Recovered tables')).open,true);
  tables.open=false;tables.listeners.toggle[0]({currentTarget:tables});assert.equal(good.inspectorView.open.tables,true,'Detached queued toggle must not overwrite the current disclosure');
  await click('transformations-next');assert(report.textContent.includes('fixture-family-6'));assert(!report.textContent.includes('fixture-family-0'));
  await click('change-next');assert.match(report.textContent,/Change 2 of 7/);assert.equal(document.activeElement.dataset.deobControl,'change-next');assert.equal(report.scrollTop,43);
  for(let i=0;i<5;i++)await click('change-next');assert.equal(document.activeElement.dataset.deobControl,'change-previous');
  ctx.state.deobfuscationRequests.set(key,{status:'error',error:'Authored retry failure'});api.renderDeobfuscationReport(api.selectedSource());
  assert.match(report.textContent,/Authored retry failure/);assert.match(report.textContent,/Last successful report remains below/);assert.equal(report.querySelectorAll('pre').length,2);
  assert.equal(api.sourceDisplayView(api.selectedSource()).content,good.representation.text);
  const corruptions=[
    value=>{value.representation.segments.shift();value.representation.text=value.representation.text.slice(good.sourceInspection.changes[0].derived_start);},
    value=>{const last=value.representation.segments.pop();value.representation.text=value.representation.text.slice(0,last.derived_start);},
    value=>{value.representation.segments[1].original_end=value.representation.segments[1].original_start;},
    value=>{value.analysis.representation.transformations[0].count++;},
    value=>{value.representation.transformations=[{id:'claimed',count:9999,detail:'Untrusted claim'}];},
    value=>{value.engine='unknown-engine';},
    value=>{value.representation.segments[0].original_end=1;},
  ];
  for(const corrupt of corruptions){payload=structuredClone(good);corrupt(payload);await api.loadDeobfuscation(api.selectedSource(),{retry:true});assert.equal(ctx.state.deobfuscationRequests.get(key).status,'error');assert.equal(ctx.state.deobfuscationCache.get(key),good);}
  // A stale control must not affect a fresh owner with different assumption mode.
  const stale=control('retry');ctx.state.deobfuscationAssumeIntrinsics=true;const before=ctx.state.deobfuscationRequests.size;await stale.listeners.click[0]();assert.equal(ctx.state.deobfuscationRequests.size,before);
  api.releaseSourcePreview(source);ctx.state.selectedArtifactId=null;api.renderDeobfuscationReport(null);assert.equal(report.deobfuscationRender,null);assert.equal(report.querySelectorAll('pre').length,0);
  sourceOwnershipReceipt.push({test:'deob_changed_spans_unicode_paging_inert_reports_focus_retry_and_admission',status:'passed',changes:7,tables:5,corruptions:corruptions.length});
}
{
  // A report is admitted whatever its size: more changes, tables, entries and
  // segments than the removed 4,096, 64, 2,048 and 250,000 caps allowed.
  const count=5000,original=Array.from({length:count},(_,i)=>`v[${i}]=1+${i};`).join('');
  const artifact=await ownedArtifact('large-report',original);artifact.content=original;
  const payload=ownedDerivedPayload(artifact,original,Array.from({length:count},(_,i)=>[`1+${i};`,`${i+1};`]));
  payload.analysis.representation.transformations=[{id:'fold',kind:'rewrite',count,detail:'Authored aggregate fixture.'}];
  payload.analysis.string_tables=Array.from({length:70},(_,i)=>({kind:`table-${i}`,offset:0,entry_count:3000,encodings:['literal'],decoded_preview:'x'.repeat(5000)}));
  payload.analysis.source.lines=4194306;
  const {api,state}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},fetch:async()=>Response.json(payload)});
  await api.loadDeobfuscation(api.selectedSource());const key=api.deobfuscationKey(api.selectedSource());
  assert.equal(state.deobfuscationRequests.get(key).status,'ready',state.deobfuscationRequests.get(key).error);
  assert.equal(state.deobfuscationCache.get(key).sourceInspection.changes.length,count);
  assert(state.deobfuscationCache.get(key).representation.segments.length>=count);
  sourceOwnershipReceipt.push({test:'deob_report_admitted_without_change_table_or_entry_caps',status:'passed',changes:count,tables:70});
}
{
  const {document,elements}=sourceReviewDOM();
  const details=document.createElement('details'),screen=document.createElement('section');
  document.querySelector=selector=>selector==='#deobfuscation-details'?details:screen;
  elements.sourceSidebar=document.createElement('aside');elements.sourceSidebar.hidden=true;
  elements.sourceSidebarToggle=document.createElement('button');
  const state={sourceSidebarOpen:false,sourceDeobfuscated:false};
  let renders=0,cancellations=0;
  const context={document,elements,state,investigationPassiveSource:true,sourceFactsPanel:{cancel(){cancellations++;}},renderSources(){renders++;}};
  runInNewContext(sourceProductionFunction('renderSourceSidebar')+appSection("      elements.sourceDeob.addEventListener('click'", "      elements.sourceWasm.addEventListener('click'"),context);
  elements.sourceDeob.listeners.click[0]();
  assert.equal(elements.sourceSidebar.hidden,true,'Cleanup must not overlay the code editor');
  assert.equal(state.sourceSidebarOpen,false,'Cleanup preserves the explicit Details preference');
  assert.equal(details.open,true);assert.equal(state.sourceDeobfuscated,true);
  elements.sourceDeob.listeners.click[0]();assert.equal(state.sourceDeobfuscated,false);assert.equal(renders,2);assert.equal(cancellations,2);
  state.sourceSidebarOpen=true;context.renderSourceSidebar();
  elements.sourceDeob.listeners.click[0]();
  assert.equal(elements.sourceSidebar.hidden,false,'Already open Details stays open');
  assert.equal(state.sourceSidebarOpen,true);
  sourceOwnershipReceipt.push({test:'static_cleanup_preserves_sidebar_visibility_and_original_toggle',status:'passed'});
}
{
  // The change is past the first 8,192 units, and an emoji lies across each end of the previews that start 512 units before it.
  const original='/*'+'x'.repeat(8189)+'😀'+'y'.repeat(495)+'*/ const result=1+2;/*'+'z'.repeat(7672)+'😀 end*/';
  const artifact=await ownedArtifact('cleanup-compare',original);artifact.content=original;
  const payload=ownedDerivedPayload(artifact,original,[['1+2','(3)']]);
  const dom=sourceReviewDOM();let api,gate=null,calls=0;
  const ctx=ownedContext({...dom,state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id,sourceDeobfuscated:true},formatByteSize:String,
    renderSources(){api?.renderDeobfuscationReport(api.selectedSource());},fetch:async()=>{calls++;if(gate)await gate.promise;return Response.json(payload);}});api=ctx.api;
  await api.loadDeobfuscation(api.selectedSource());
  const source=api.selectedSource(),good=source.deobfuscation,view=good.inspectorView,key=api.deobfuscationKey(source);
  assert.equal(good.sourceInspection.derivedSha256,await ownershipHash(payload.representation.text));
  assert.match(dom.elements.deobfuscationReport.textContent,/Recovery is partial in scope/);
  api.toggleStaticCleanupComparison(source,view);
  const previews=dom.elements.deobfuscationReport.querySelectorAll('pre').filter(n=>n.dataset.deobControl.startsWith('comparison-'));
  assert.equal(previews.length,2);
  for(const pre of previews){assert(pre.textContent.length<=8192);assert(!/[\uD800-\uDBFF]$/.test(pre.textContent));}
  // Both previews hold the change itself, not the text ahead of it that is the same on each side.
  assert(previews.every(pre=>pre.textContent.startsWith('😀y')));
  assert(previews[0].textContent.includes('const result=1+2;'));assert(previews[1].textContent.includes('const result=(3);'));
  assert.match(dom.elements.deobfuscationReport.textContent,/Original · preview at the first change/);assert.match(dom.elements.deobfuscationReport.textContent,/Cleaned · preview at the first change/);
  assert.match(dom.elements.deobfuscationReport.textContent,/Preview shows 8191 of 16390 UTF-16 units, from unit 8191\./);
  api.toggleStaticCleanupComparison(source,view);assert.equal(view.compare,false);
  gate=ownedDeferred();const pending=api.loadDeobfuscation(api.selectedSource(),{retry:true});
  const request=ctx.state.deobfuscationRequests.get(key),signal=request.controller.signal;
  api.discardStaticCleanup(source,view);
  assert(signal.aborted);assert.equal(request.status,'cancelled');assert.equal(ctx.state.deobfuscationCache.size,0);
  assert.equal(ctx.state.sourceDeobfuscated,false);assert.equal(artifact.content,original);assert.equal(artifact.sha256,await ownershipHash(original));
  gate.resolve();await pending;assert.equal(ctx.state.deobfuscationCache.size,0);
  await api.loadDeobfuscation(api.selectedSource());assert.equal(calls,2,'Discard requires explicit retry');
  gate=null;await api.loadDeobfuscation(api.selectedSource(),{retry:true});assert.equal(calls,3);
  const fresh=api.selectedSource().deobfuscation;
  api.discardStaticCleanup(source,view);assert.equal(ctx.state.deobfuscationCache.get(key),fresh,'Stale discard cannot delete replacement result');
  sourceOwnershipReceipt.push({test:'static_cleanup_hash_bounded_comparison_unicode_discard_late_reply_retry_stale_controls',status:'passed'});
}
{
  const original='const result=1+2;',artifact=await ownedArtifact('deob-cancel',original);artifact.content=original;
  const gate=ownedDeferred();let calls=0;
  const {api,state}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},fetch:async()=>{calls++;await gate.promise;return Response.json(ownedDerivedPayload(artifact,original,[['1+2','(3)']]));}});
  const source=api.selectedSource(),key=api.deobfuscationKey(source),pending=api.loadDeobfuscation(source),request=state.deobfuscationRequests.get(key);
  api.cancelDeobfuscation(source,request);assert.equal(request.status,'cancelled');await api.loadDeobfuscation(source);assert.equal(calls,1);
  const newer=api.loadDeobfuscation(source,{retry:true}),newRequest=state.deobfuscationRequests.get(key);api.cancelDeobfuscation(source,request);assert.equal(newRequest.status,'loading');api.cancelDeobfuscation(source,newRequest);
  gate.resolve();await Promise.all([pending,newer]);assert.equal(state.deobfuscationCache.size,0);assert.equal(request.status,'cancelled');
  const second=ownedDeferred();const hash=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(original));let hashing=false;
  const hashCtx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},crypto:{subtle:{digest(){hashing=true;return second.promise;}}},fetch:async()=>Response.json(ownedDerivedPayload(artifact,original,[['1+2','(3)']]))});
  const hashPending=hashCtx.api.loadDeobfuscation(hashCtx.api.selectedSource());for(let i=0;i<20&&!hashing;i++)await new Promise(resolve=>setTimeout(resolve,1));assert(hashing);
  hashCtx.api.cancelDeobfuscation(hashCtx.api.selectedSource());second.resolve(hash);await hashPending;assert.equal(hashCtx.state.deobfuscationCache.size,0);
  sourceOwnershipReceipt.push({test:'deob_explicit_cancel_late_body_and_digest_no_implicit_retry',status:'passed'});
}
{
  const original='const result="'+('x'.repeat(2047))+'😀'+('y'.repeat(64))+'";',artifact=await ownedArtifact('101',original);artifact.content=original;
  const before=original.slice(13,-1),payload=ownedDerivedPayload(artifact,original,[[before,'("short")']]);
  const {document,elements}=sourceReviewDOM();const navigated=[];
  const context=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},document,elements,formatByteSize:String,
    sourceFactsPanel:{original:()=>undefined,cancel(){},model:{status:'ready',error:''},navigate:async range=>navigated.push(range)},fetch:async()=>Response.json(payload)});
  await context.api.loadDeobfuscation(context.api.selectedSource());context.api.renderDeobfuscationReport(context.api.selectedSource());
  const report=elements.deobfuscationReport,pre=report.querySelectorAll('pre')[0];assert(pre.textContent.length<=2048);assert(!/[\uD800-\uDBFF]$/.test(pre.textContent));assert.match(report.textContent,/Snippet shows/);
  const good=context.api.selectedSource().deobfuscation;await context.api.revealDeobfuscationChange(context.api.selectedSource(),good.inspectorView);
  assert.equal(navigated.length,1);assert.equal(navigated[0].start,payload.representation.segments[1].original_start);assert.equal(navigated[0].end,payload.representation.segments[1].original_end);
  sourceOwnershipReceipt.push({test:'deob_bounded_snippet_and_verified_original_range_handoff',status:'passed'});
}

{
  for (const action of ['option','replacement','selection','eviction']) {
    const original='const result=1+2;',artifact=await ownedArtifact('102',original);artifact.content=original;
    const payload=ownedDerivedPayload(artifact,original,[['1+2','(3)']]),gate=ownedDeferred();let navigations=0;
    const {document,elements}=sourceReviewDOM();
    const ctx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},document,elements,formatByteSize:String,fetch:async()=>Response.json(payload)});
    await ctx.api.loadDeobfuscation(ctx.api.selectedSource());const source=ctx.api.selectedSource(),good=source.deobfuscation,view=good.inspectorView,key=ctx.api.deobfuscationKey(source);
    const facts=sourceFactsUI.createSourceFactsController({getSource:ctx.api.selectedSource,protocol:'http:',onChange(){},onNavigate(){navigations++;},cryptoApi:crypto,
      fetcher:async()=>{await gate.promise;return new Response(original,{headers:{'X-Artifact-Total-Bytes':String(Buffer.byteLength(original)),'X-Artifact-Offset':'0','X-Artifact-Truncated':'false'}});}});
    ctx.sandbox.sourceFactsPanel=facts;
    const pending=ctx.api.revealDeobfuscationChange({...source,deobfuscationAssumption:false},view);assert(view.revealing);
    if(action==='option')ctx.state.deobfuscationAssumeIntrinsics=true;
    if(action==='replacement')ctx.state.deobfuscationCache.set(key,{...good,inspectorView:{change:0,pages:{},open:{},notice:''}});
    if(action==='selection')ctx.api.updateDeobfuscationView(source,view,'changes',1);
    if(action==='eviction')ctx.api.releaseSourcePreview(source);
    gate.resolve();await pending;assert.equal(navigations,0,action);assert.equal(view.revealing,false,action);assert.notEqual(facts.model.status,'loading-source',action);
  }
  sourceOwnershipReceipt.push({test:'deob_reveal_guard_before_real_facts_navigation_option_report_selection_eviction',status:'passed'});
}
{
  const original='const result=1+2;',artifact=await ownedArtifact('103',original);artifact.content=original;
  const payload=ownedDerivedPayload(artifact,original,[['1+2','(3)']]),oldGate=ownedDeferred(),factsGate=ownedDeferred();let factsSignal;
  const dom=sourceReviewDOM();
  const ctx=ownedContext({...dom,formatByteSize:String,state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id},fetch:async()=>Response.json(payload)});
  await ctx.api.loadDeobfuscation(ctx.api.selectedSource());const source=ctx.api.selectedSource(),view=source.deobfuscation.inspectorView;
  const facts=sourceFactsUI.createSourceFactsController({getSource:ctx.api.selectedSource,protocol:'http:',onChange(){},onNavigate(){throw Error('Retired reveal navigated');},cryptoApi:crypto,
    fetcher:async(url,options)=>{if(url.startsWith('/api/source-facts')){factsSignal=options.signal;await factsGate.promise;return Response.json({});}await oldGate.promise;return new Response(original);}});
  ctx.sandbox.sourceFactsPanel=facts;const old=ctx.api.revealDeobfuscationChange(source,view);facts.cancel();const unrelated=facts.load();assert(factsSignal&&!factsSignal.aborted);
  ctx.api.retireDeobfuscationReveal(view);assert.equal(factsSignal.aborted,false,'Retiring an old reveal must not cancel newer unrelated Facts work');
  facts.cancel();oldGate.resolve();factsGate.resolve();await Promise.all([old,unrelated]);
  sourceOwnershipReceipt.push({test:'deob_owned_reveal_cancellation_preserves_unrelated_facts',status:'passed'});
}

{
  const text='const a = 1;', artifact={...await ownedArtifact('mapped',text),source_type:'artifact',content:text};
  for(const mode of ['pretty','derived']) {
    const {document,elements}=sourceReviewDOM();let navigation;
    const {api,state}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:artifact.artifact_id,sourceFormatted:mode==='pretty',sourceDeobfuscated:mode==='derived'},document,elements,
      appendSourceSyntax:(node,tokens)=>{node.textContent=tokens.map(value=>value.text).join('');},applySourceSearch(){},
      revealOriginalLine:(source,line,column)=>{navigation={source,line,column};}});
    const view={content:text,lineMap:[{originalLine:0,originalColumn:4}],...(mode==='pretty'?{formatted:{}}:{derived:{}})};
    api.renderSourceContent(artifact,view);const gutter=elements.sourceCode.children[0].querySelector('.source-gutter');
    for(let refresh=0;refresh<3;refresh++){api.renderSourceContent(artifact,view);assert.equal(gutter.disabled,false);assert.equal(gutter.getAttribute('aria-label'),'Show original source at line 1');}
    gutter.listeners.click[0]({stopPropagation(){}});assert.equal(navigation.line,0);assert.equal(navigation.column,4);
    // Retained original source is read-only; its gutter never becomes an action.
    state.sourceFormatted=false;state.sourceDeobfuscated=false;api.renderSourceContent(artifact,{content:text,lineMap:null});
    assert.equal(elements.sourceCode.children[0].querySelector('.source-gutter').getAttribute('aria-label'),'Retained source line');
    assert.equal(elements.sourceCode.children[0].querySelector('.source-gutter').disabled,true);
  }
  sourceOwnershipReceipt.push({test:'review_mapped_artifact_gutters_survive_refresh',status:'passed',representations:['pretty','derived']});
}
{
  const {document,elements}=sourceReviewDOM();const first=await ownedArtifact('retry-1'),second=await ownedArtifact('retry-2','second');
  first.loadError='Synthetic preview error';second.content='second';
  const {api,state,sandbox}=ownedContext({state:{artifacts:[first,second],selectedArtifactId:first.artifact_id},document,elements,
    textElement:(tag,kind,text)=>{const node=document.createElement(tag);node.className=kind;node.textContent=text;return node;},
    appendSourceSyntax:(node,tokens)=>{node.textContent=tokens.map(value=>value.text).join('');},applySourceSearch(){}});
  const key=api.deobfuscationKey({...first,source_type:'artifact'}),analysis=ownedPayload(first,'const a = 1;');state.deobfuscationCache.set(key,analysis);
  api.renderSourceContent(api.selectedSource());const retry=elements.sourceCodeEmpty.children[1];assert(retry.listeners.click);
  api.releaseSourcePreview({...first,source_type:'artifact'});state.selectedArtifactId=second.artifact_id;api.renderSourceContent(api.selectedSource());
  assert.equal(elements.sourceCodeEmpty.hidden,true);assert.equal(elements.sourceCodeEmpty.children.length,0);assert.equal(state.deobfuscationCache.size,0);
  // Even an externally retained old handler receives descriptor-only data.
  state.selectedArtifactId=first.artifact_id;let received;
  sandbox.sourceIsCurrent=source=>{received=source;return false;};retry.listeners.click[0]();
  assert(received);for(const key of ['content','deobfuscation','controller'])assert.equal(Object.hasOwn(received,key),false);
  sourceOwnershipReceipt.push({test:'review_hidden_retry_dom_and_bound_reference_release',status:'passed',hiddenRetryNodes:0});
}
// Test-only observation of the actual loader promises. Each wrapper calls its
// loader exactly once with the original receiver/arguments and returns the same
// promise. Receipts contain identities/status only, never source text or payloads.
function sourceOwnershipOperationObserver(loaders, identify) {
  const entries=new Map(),failures=[];let sequence=0,failureCount=0,pendingCount=0;
  const settle=(entry,status,error)=>{
    entry.status=status;entry.settled_at=Date.now();pendingCount--;
    if(status!=='fulfilled'){
      entry.error_name=String(error?.name??'Error').slice(0,64);entry.error_message=String(error?.message??error).slice(0,256);
      failureCount++;failures.push({...entry});if(failures.length>64)failures.shift();
    }
  };
  const observe=(promise,entry)=>{promise.then(()=>settle(entry,'fulfilled'),error=>settle(entry,'rejected',error));};
  const wrappers=Object.fromEntries(Object.entries(loaders).map(([kind,loader])=>[kind,function(...args){
    const entry={id:++sequence,kind,identity:identify(args[0]),status:'pending',started_at:Date.now(),settled_at:null};
    entries.set(entry.id,entry);pendingCount++;
    // This observer is installed only for the three held-operation cases.
    // Overflow fails receipt lookup rather than changing production execution.
    while(entries.size>64)entries.delete(entries.keys().next().value);
    try {const promise=Reflect.apply(loader,this,args);observe(promise,entry);return promise;}
    catch(error){settle(entry,'threw',error);throw error;}
  }]));
  return {wrappers,read:id=>entries.has(id)?{...entries.get(id)}:null,failures:()=>({count:failureCount,pending:pendingCount,entries:failures.map(entry=>({...entry}))}),
    pending:(kind,identity)=>[...entries.values()].filter(entry=>entry.kind===kind&&entry.identity===identity&&entry.status==='pending').map(entry=>({...entry}))};
}

// Shared history must restore only after the actual preview renderer settles.
// The DOM is inert: scroll clamping, geometry and keyboard acceptance still need CI.
const sourceHistoryNavigation = await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');
async function sourceHistoryFixture(kind = 'artifact') {
  const {document,elements}=sourceReviewDOM(),frames=[],reads=[],held=ownedDeferred();
  elements.signalRenderList=document.createElement('div');
  const text=Array.from({length:100},(_,line)=>`const row${line} = "${'x'.repeat(120)}";`).join('\n');
  const artifact={...await ownedArtifact('7',text),content:text};
  if(kind==='wasm'){artifact.kind='wasm';artifact.mime_type='application/wasm';}
  for(const name of ['sourceLocation','sourceSize','sourceHash','sourceViewKind','sourceWasm','sourcePretty','sourceDeob','sourceHookPivot','requestFilter'])elements[name]=document.createElement('button');
  const screens=Object.fromEntries(['sources','tools','signals'].map(name=>[name,document.createElement('section')]));
  for(const [name,node] of Object.entries(screens)){node.id=`screen-${name}`;node.hidden=name!=='sources';}
  elements.sourceCodeWrap.id='source-code-wrap';elements.sourceTree.id='source-tree';
  screens.sources.append(elements.sourceCodeWrap,elements.sourceTree,elements.sourcePretty);
  screens.signals.append(elements.signalRenderList);
  elements.sourceCodeWrap.append(elements.sourceCode,elements.sourceCodeEmpty);
  elements.sourcePretty.id='source-pretty';
  const back=document.createElement('button'),forward=document.createElement('button'),notice=document.createElement('p'),bar=document.createElement('div');back.id='investigation-back';forward.id='investigation-forward';
  back.disabled=true;forward.disabled=true;
  const byId=new Map([...Object.values(screens),...Object.values(elements),back,forward].filter(node=>node.id).map(node=>[`#${node.id}`,node]));
  byId.set('#investigation-decode-range',document.createElement('button'));
  for(const node of [...Object.values(screens),...Object.values(elements)]){
    const matches=node.matches.bind(node);node.matches=selector=>selector.startsWith('#')?selector===`#${node.id}`:matches(selector);
  }
  screens.sources.querySelectorAll=selector=>selector.includes(',')?[elements.sourceCodeWrap,elements.sourceTree]:Object.values(elements).filter(node=>node.matches(selector));
  screens.sources.querySelector=selector=>byId.get(selector)??null;
  document.querySelector=selector=>selector==='.screen:not([hidden])'?Object.values(screens).find(node=>!node.hidden):selector==='#investigation-notice'?notice:selector==='#investigation-navigation'?bar:byId.get(selector)??null;
  document.querySelectorAll=selector=>selector==='.screen'?Object.values(screens):[];
  document.getElementById=id=>Object.values(screens).find(node=>node.id===id)??byId.get(`#${id}`)??null;
  bar.querySelector=()=>({open:false});
  const noop=()=>{};
  const fixture=ownedContext({elements,document,CSS:{escape:value=>value},requestAnimationFrame:fn=>frames.push(fn),
    state:{artifacts:[artifact],requests:[],decoderSteps:[],selectedArtifactId:'7',
      sourceCollection:'captured',sourceFactsOpen:false,openArtifactIds:['7']},
    sourceFactsPanel:{original:()=>undefined,sync:noop,cancel:noop},float32Panel:{cancel:noop},evidenceWorkspace:{setVisible:noop,sync:noop},
    renderDebugger:noop,renderSourceTree:noop,renderSourcePane:noop,renderSourceTabs:noop,renderSourceFacts:noop,renderDeobfuscationReport:noop,
    renderTools:noop,refreshDecoderEngine:noop,formatByteSize:String,applySourceSearch:noop,
    // Sources names no main control, and this check opens no other screen by a link.
    screenMainControls:{},
    appendSourceSyntax(node,tokens){node.textContent=tokens.map(token=>token.text).join('');},
    fetch:async(url,options)=>{reads.push({url,signal:options.signal});if(url.startsWith('/api/artifacts?'))return Response.json({count:1,artifacts:[Object.fromEntries(sourceFactsUI.sourceFactsFields.filter(key=>Object.hasOwn(artifact,key)).map(key=>[key,artifact[key]]))]});return held.promise;},
    productionFunctions:[...ownershipFunctionNames.filter(name=>!['renderSourceTabs','renderDeobfuscationReport'].includes(name)), 'renderSources','showScreen','focusScreen','loadWasmInspection'],
    productionSource:sourceHistoryNavigation+'\ninvestigationNavigation=createInvestigationHistory({snapshot:investigationSnapshot,restore:restoreInvestigation,changed({back,forward}){document.querySelector("#investigation-back").disabled=!back;document.querySelector("#investigation-forward").disabled=!forward;}});',
    productionExports:['investigationSnapshot','restoreInvestigation','retireInvestigationReturn','history:investigationNavigation','pendingReturn:()=>investigationPendingReturn']});
  const {state,api}=fixture;
  // Observe the actual production promises. A fixed number of setImmediate
  // turns can expire before WebCrypto finishes, even though the UI is correct.
  const completion=sourceOwnershipOperationObserver({artifact:api.loadArtifactContent,wasm:api.loadWasmInspection},api.sourceIdentity);
  fixture.sandbox.loadArtifactContent=completion.wrappers.artifact;
  fixture.sandbox.loadWasmInspection=completion.wrappers.wasm;
  if(kind==='wasm'){
    // The backend's first page of this module, read before the history entry is saved.
    state.sourceWasm=true;
    const reading=fixture.sandbox.fetch;
    fixture.sandbox.fetch=async()=>Response.json({...wasmReport,artifact_id:'7',sha256:artifact.sha256,byte_size:artifact.byte_size});
    await fixture.sandbox.wasmInspection.open(artifact);
    fixture.sandbox.fetch=reading;
    assert.equal(fixture.sandbox.wasmInspection.state(artifact).status,'ready');
  }
  api.renderSources();elements.sourcePretty.focus();elements.sourceCodeWrap.scrollTop=713;elements.sourceCodeWrap.scrollLeft=143;elements.sourceTree.scrollTop=81;
  const saved=api.investigationSnapshot();
  api.showScreen('tools');
  api.releaseSourcePreview(api.selectedSource());
  if(kind==='wasm')fixture.sandbox.wasmInspection=fixture.sandbox.newWasmInspection();
  frames.length=0;
  const flush=async()=>{await new Promise(resolve=>setImmediate(resolve));for(const callback of frames.splice(0))callback();};
  const settle=async()=>{
    const deadline=Date.now()+5000;
    do {
      await flush();
      if(completion.failures().pending===0&&api.pendingReturn()===null&&frames.length===0)return;
      await new Promise(resolve=>setTimeout(resolve,1));
    }while(Date.now()<deadline);
    assert.fail('Sources history production loader/return did not reach observable completion');
  };
  return {...fixture,elements,document,held,reads,text,saved,frames,screens,notice,flush,settle};
}
for(const kind of ['artifact']) {
  const fixture=await sourceHistoryFixture(kind),{api,held,reads,elements,document,text,flush}=fixture;
  assert(api.history.back());await flush();assert.equal(reads.length,1,'Shared Back deduplicates the selected preview read');
  assert.match(elements.sourceCodeEmpty.textContent,/Reading the immutable artifact bytes/);
  held.resolve(new Response(text));
  await fixture.settle();
  assert.equal(elements.sourceCodeWrap.scrollTop,713,`${kind}: Back restores vertical scroll after preview completion`);
  assert.equal(elements.sourceCodeWrap.scrollLeft,143,`${kind}: Back restores horizontal scroll after preview completion`);
  assert.equal(elements.sourceTree.scrollTop,81);assert.equal(document.activeElement,elements.sourcePretty);
  assert(api.history.forward());assert.equal(fixture.screens.tools.hidden,false);
}
for(const kind of ['artifact']) for(const interruption of ['interaction','forward','identity','error']) {
  const fixture=await sourceHistoryFixture(kind),{api,state,held,elements,document,text,flush}=fixture;
  assert(api.history.back());await flush();
  if(interruption==='interaction')api.retireInvestigationReturn();
  if(interruption==='forward')assert(api.history.forward());
  if(interruption==='identity'){
    state.artifacts[0]={...state.artifacts[0],session_id:'2',content:'newer source',loading:false};
    api.renderSources();
  }
  elements.sourceTree.scrollTop=777;elements.sourceTree.focus();
  held.resolve(interruption==='error'?new Response('{}',{status:503}):new Response(text));
  await fixture.settle();
  if(interruption==='error'){
    assert.match(elements.sourceCodeEmpty.textContent,/unavailable/i);
    assert.equal(document.activeElement.id,'investigation-forward','When saved focus and the consumed Back control are disabled, Forward owns focus');
  } else {
    assert.equal(elements.sourceTree.scrollTop,777,'Late readers cannot restore superseded pane scroll');
    if(interruption==='forward')assert.notEqual(document.activeElement,elements.sourcePretty,'A Source reader cannot reclaim focus after Forward');
    else assert.equal(document.activeElement,elements.sourceTree,`${kind}/${interruption}: late readers cannot reclaim newer focus`);
  }
  assert.equal(api.pendingReturn(),null,'Terminal or superseded returns release their metadata');
}
{
  const fixture=await sourceHistoryFixture('wasm'),{api,held,reads,elements,text,flush}=fixture;
  assert(api.history.back());held.resolve(new Response(text));
  await fixture.settle();
  assert.equal(reads.length,1,'Passive Back cannot automatically run an evicted static inspection');
  assert.doesNotMatch(elements.sourceCodeEmpty.textContent,/Inspecting immutable module bytes/,'An evicted report with no read in flight is not loading');
  assert.match(elements.sourceCodeEmpty.textContent,/released|Retry inspection/);
  await api.refreshArtifacts();assert.equal(reads.filter(read=>read.url.startsWith('/api/wasm')).length,0,'A passive return stays passive on later catalog refresh');
  assert.match(elements.sourceViewKind.textContent,/released/);
  assert.equal(api.pendingReturn(),null);
  let inspections=0;
  fixture.sandbox.fetch=async()=>{inspections++;return Response.json({...wasmReport,artifact_id:'7',sha256:api.selectedSource().sha256,byte_size:api.selectedSource().byte_size});};
  const retry=elements.sourceCodeEmpty.querySelector('button');assert.equal(retry.textContent,'Retry inspection');
  api.retireInvestigationReturn();retry.listeners.click[0]();
  await fixture.settle();
  assert.equal(inspections,1);assert.equal(elements.sourceCode.hidden,false);assert.match(elements.sourceLanguage.textContent,/WASM disassembly/);
}
console.log('PASS shared Sources Back/Forward after preview and WASM report eviction through actual selection, shell, readers and renderer (DOM fixture; not rendered QA)');

if (process.env.REB_SOURCE_OWNERSHIP_BACKEND_URL) {
  const endpoint=new URL(process.env.REB_SOURCE_OWNERSHIP_BACKEND_URL);
  assert(endpoint.protocol==='http:' && ['127.0.0.1','localhost','[::1]'].includes(endpoint.hostname),'Sources fixture backend must be loopback');
  const catalog=await (await fetch(new URL('/api/artifacts?limit=500',endpoint))).json();
  const {state,api}=ownedContext({state:{artifacts:catalog.artifacts},fetch:(url,options)=>fetch(new URL(url,endpoint),options)});
  const javascript=state.artifacts.filter(source=>source.kind==='javascript');assert(javascript.length);
  for(const artifact of javascript) {
    state.selectedArtifactId=artifact.artifact_id;await api.loadArtifactContent(artifact);assert.equal(artifact.loadError,null);
    const original=artifact.content;
    for(const intrinsics of [false,true]) {
      state.deobfuscationAssumeIntrinsics=intrinsics;await api.loadDeobfuscation(api.selectedSource());
      const request=state.deobfuscationRequests.get(api.deobfuscationKey(api.selectedSource()));assert.equal(request.status,'ready',request.error);
      assert.equal(api.sourceDisplayView(api.selectedSource()).content,original);assert.equal(artifact.content,original);
    }
    const response=await fetch(new URL(`/api/artifacts/${artifact.artifact_id}/content?limit=2097152`,endpoint));
    assert.equal(await ownershipHash(new Uint8Array(await response.arrayBuffer())),artifact.sha256);
  }
  sourceOwnershipReceipt.push({test:'real_rust_worker_http_to_sources_admission',status:'passed',artifacts:javascript.length,intrinsicModes:2});
}
console.log('PASS Sources pending refresh owners, analyzer identity/hash/maps, worker targets, cursor scope, explicit retry, close/eviction byte bounds, bounded hex, stable editor and keyboard tab handlers (not rendered QA)');

export {ownedDerivedPayload, sourceOwnershipOperationObserver};
