import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext,createContext,runInContext} from 'node:vm';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';

export async function checkInvestigationCore(root) {
  const app = await readResearchUiApp(root);
  const requestRoot = app.slice(app.indexOf('      function requestTraceRoot('),app.indexOf('      function requestSignalProfileSelection('));
  const source = await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');
  const model = runInNewContext(`function integerText(event,field){return String(event[field]);}\n${requestRoot}\n${source}\n;({investigationId,investigationEventIdentity,investigationArtifactIdentity,investigationRequestIdentity,investigationSame,investigationResolve,createInvestigationHistory})`);
  const event={session_id:'18446744073709551615',process_id:17,sequence_number:'9007199254740993',request_id:'91',type:'request_started'};
  const request={id:'native',origin:'live',operation:'request_started',events:[event]};
  const identity=model.investigationRequestIdentity(request);
  assert.equal(identity.session,event.session_id);assert.equal(identity.sequence,event.sequence_number);
  for(const bad of ['01','-1','18446744073709551616','1e3',NaN,9007199254740992,{},null]) assert.equal(model.investigationId(bad),null);
  for(const field of ['session_id','sequence_number','process_id']) assert.equal(model.investigationEventIdentity({...event,[field]:'0'}),null);
  assert.equal(model.investigationRequestIdentity({...request,origin:'demo'}),null);
  const otherProcess=model.investigationRequestIdentity({...request,events:[{...event,process_id:18}]});
  assert.equal(otherProcess.type,'captured-request');assert.equal(model.investigationSame(otherProcess,identity),false,'The same row id from another process is not the same request');
  assert.equal(model.investigationRequestIdentity({...request,events:[{...event,request_id:'0'}]}),null,'A zero request id is not an exact identity');
  const artifact={session_id:'11',artifact_id:'7',sha256:'a'.repeat(64),byte_size:100};
  const artifactId=model.investigationArtifactIdentity(artifact);
  for(const altered of [{session_id:'12'},{sha256:'b'.repeat(64)},{byte_size:99},{artifact_id:'8'}]) assert.equal(model.investigationSame(artifactId,model.investigationArtifactIdentity({...artifact,...altered})),false);
  assert.equal(model.investigationResolve(artifactId,[],model.investigationArtifactIdentity).status,'stale');
  assert.equal(model.investigationResolve(artifactId,[artifact,artifact],model.investigationArtifactIdentity).status,'ambiguous');
  assert.equal(model.investigationResolve(artifactId,[{...artifact,session_id:'12'},artifact],model.investigationArtifactIdentity).record,artifact);
  let current=0, allow=true, view;
  const history=model.createInvestigationHistory({snapshot:()=>({value:current}),restore:entry=>{if(!allow)return false;current=entry.value;return true;},changed:next=>{view=next;}});
  for(let i=0;i<100;i++){history.record();current++;}
  assert.equal(view.count,24); assert.equal(view.back.value,99);
  allow=false;assert.equal(history.back(),false);assert.equal(view.count,24);assert.equal(current,100,'Unavailable destination must leave source intact');
  allow=true;assert(history.back());assert.equal(current,99);assert(history.forward());assert.equal(current,100);
  for(let i=0;i<24;i++) assert(history.back());assert.equal(current,76);assert.equal(history.back(),false);
  history.record();current=101;assert.equal(history.forward(),false,'New branch retires forward history');
  history.clear();assert.equal(view.count,0);
  assert(!/localStorage|sessionStorage|pushState|replaceState/.test(source),'Evidence navigation never persists history');
  for(const asset of ['apps/origin-trace-backend/src/app.rs','apps/research-ui/macos/OriginTraceApp.swift','scripts/build-research-app.sh','apps/research-ui/index.html']) assert((await readFile(join(root,asset),'utf8')).includes('investigation_navigation.js'),asset);
  const evidence = runInNewContext(evidenceModelsSource(root)+';({isBrokerResponse,isOriginTraceResponse,requestsFromEvents})',{TextDecoder});
  const fixture = investigationFixture({handle:async()=>false,release(){}});
  assert(evidence.isBrokerResponse({count:1,events:[fixture.event]}),'Synthetic investigation event must pass normal broker admission');
  assert(evidence.isOriginTraceResponse(fixture.trace),'Synthetic trace must pass the production trace contract');
  const captureTrace = structuredClone(fixture.trace);
  captureTrace.gaps.push({reason:'capture_gap',after_step:0,detail:'The retained stream contains native queue-drop markers; this does not identify a missing predecessor.'});
  captureTrace.coverage.gap_count = 2;
  assert(evidence.isOriginTraceResponse(captureTrace),'Queue-loss coverage must remain visible in the production trace consumer');
  const coverageStart = app.indexOf('          const {linked_steps: linked, gap_count: gaps} = trace.coverage;');
  const coverage = app.slice(coverageStart,app.indexOf('        } else {',coverageStart));
  const coverageValue = {};
  runInNewContext(coverage,{trace:captureTrace,elements:{coverageValue}});
  assert.match(coverageValue.textContent,/2 reported gaps/);
  assert.doesNotMatch(coverageValue.textContent,/missing predecessor|predecessor coverage/);
  assert.match(coverageValue.title,/do not identify missing links or prove value flow/);
  const labelsStart = app.indexOf('const gapLabels = {');
  const gapLabels = runInNewContext(`(() => {${app.slice(labelsStart,app.indexOf('};',labelsStart)+2)} return gapLabels;})()`);
  assert.equal(gapLabels.capture_gap,'Records were lost · not known to belong to this trace','a lost record says what is known, not the name of a queue');
  // Fixture counterexample: session replacement retires a selection, not every
  // request. Derive each replacement through the real /api/events handler/model.
  const fixtureRequests=async session=>{
    fixture.session=session;let body;
    await fixture.handle({url:'/api/events?limit=5000',method:'GET'},{writeHead(){},end:value=>{body=JSON.parse(value);}});
    assert(evidence.isBrokerResponse(body));
    return evidence.requestsFromEvents(body.events,'live');
  };
  const originalRequests=await fixtureRequests('11'),oldIdentity=model.investigationRequestIdentity(originalRequests[0]);
  const replacedRequests=await fixtureRequests('12');
  assert.equal(replacedRequests.length,1,'A stale selection notice does not mean the retained request window is empty');
  assert.equal(model.investigationResolve(oldIdentity,replacedRequests,model.investigationRequestIdentity).status,'stale');
  const retiredSelection={selectedRequestId:originalRequests[0].id,trafficDetailOpen:true,originTraceGeneration:0,signalProfileGeneration:0};
  const resetSelection=app.slice(app.indexOf('      function resetRequestSelection('),app.indexOf('      function renderRequestCount('));
  runInNewContext(resetSelection+';resetRequestSelection()',{state:retiredSelection,evidencePackagePanel:{sync(){}},passiveSecurityPanel:{sync(){}}});
  assert.equal(retiredSelection.selectedRequestId,null);assert.match(retiredSelection.trafficSelectionNotice,/left the retained capture window/);
  assert.equal(retiredSelection.trafficDetailOpen,true,'Retiring the old identity intentionally leaves its inspector open; later QA must close it through the control');
  const freshRequests=await fixtureRequests('14'),freshIdentity=model.investigationRequestIdentity(freshRequests[0]);
  assert.equal(freshRequests.length,1);assert.equal(freshIdentity.session,'14');assert.equal(freshIdentity.request,'91');
  assert.equal(model.investigationResolve(freshIdentity,freshRequests,model.investigationRequestIdentity).status,'ready');
  assert.equal(model.investigationResolve(freshIdentity,await fixtureRequests('13'),model.investigationRequestIdentity).status,'stale');
  console.log('PASS investigation fixture counterexample: stale selection can coexist with a retained replacement; fresh exact request comes from normal event admission (not rendered QA)');
  await checkNativeRequestBacktrace(root);
  await checkSidebarNavigation(root);
  await checkWorkspaceNames(root, source);
  await checkInvestigationReturns(root);
  await checkCollectionNavigation(root, source);
  console.log('PASS investigation exact identity, u64 boundaries, cross-process separation, stale/ambiguous resolution, bounded branching return history and packaged asset wiring (not rendered QA)');
}

// Exercise the real chooser, root selector and trace reader for native Traffic
// rows, with only DOM leaves and HTTP delivery faked.
export async function checkNativeRequestBacktrace(root) {
  const app=await readResearchUiApp(root);
  const models=evidenceModelsSource(root);
  const navigation=await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');
  const section=(a,b)=>{const start=app.indexOf(a),end=app.indexOf(b,start+1);assert(start>=0&&end>start,`Missing retained app boundary: ${a} → ${b}`);return app.slice(start,end);};
  const fixture=investigationFixture({handle:async()=>false,release(){}});
  const initiated={...fixture.event,type:'request_initiated'};
  const started={...fixture.event,process_id:23,sequence_number:'52',request_id:'200',
    type:'request_started',initiator_process_id:17,initiator_request_id:91};
  const trace={...fixture.trace,request_id:'200',steps:[
    {...fixture.trace.steps[0],event:{session_id:'11',process_id:23,sequence_number:'52'},request_id:'200'},
    {...fixture.trace.steps[0],operation:'request_initiated',relation:'request_initiator'}
  ],gaps:[{...fixture.trace.gaps[0],after_step:1}],
    coverage:{linked_steps:1,observed_links:1,correlated_links:0,time_adjacent_links:0,gap_count:1,percent:50}};
  const node=()=>({dataset:{},children:[],replaceChildren(...children){this.children=children;},
    querySelectorAll:()=>[],removeAttribute(name){delete this[name];}});
  const elements=Object.fromEntries(['traceRequest','traceLoad','backtraceSubtitle','traceContent','traceEmpty',
    'traceEvidence','traceFirstRequest','traceNotice','traceEmptyTitle','traceEmptyMessage','backtraceSteps',
    'traceStepDetails','coverageValue'].map(name=>[name,node()]));
  const state={requests:[],selectedRequestId:null,originTrace:null,originTraceKey:null,
    originTraceStatus:'idle',originTraceGeneration:0};
  const reads=[],rendered=[];
  const context={state,elements,TextDecoder,TextEncoder,URL,URLSearchParams,atob,Uint8Array,
    AbortController,setTimeout,clearTimeout,location:{protocol:'http:'},
    document:{activeElement:null,createElement:node},traceStepElement:model=>{rendered.push(model);return node();},traceStepDetails(){},renderEvidence(){},
    sourceFactsReadBytes:async response=>new TextEncoder().encode(JSON.stringify(await response.json())),
    fetch:async url=>{reads.push(new URL(url,'http://fixture.invalid'));return {ok:true,status:200,headers:{get:()=>null},json:async()=>trace};}};
  const api=runInNewContext(models+'\n'+navigation+'\n'+
    section('      function requestTraceRoot(', '      function requestSignalProfileSelection(')+
    section('      function originTraceSelection(', '      function traceStepDetails(')+
    section('      function renderBacktrace(', '      function collectionFolder(')+
    ';({isBrokerEvent,isOriginTraceResponse,requestsFromEvents,requestTraceRoot,rendererRequestOf,rendererProcessOf,originTraceSelection,refreshOriginTrace,renderBacktrace,traceLinkClass})',context);
  assert(api.isBrokerEvent(initiated));assert(api.isBrokerEvent(started));assert(api.isOriginTraceResponse(trace));
  const native=api.requestsFromEvents([initiated,started]);
  assert.equal(native.length,1,'Explicit initiator identifiers group the native observations');
  assert.equal(api.rendererProcessOf(native[0]),initiated.process_id);
  const [lost]=api.requestsFromEvents([started]);
  assert.equal(api.rendererRequestOf(lost),null);
  assert.equal(api.rendererProcessOf(lost),initiated.process_id,'Without its own record, the browser names the renderer that made a request');
  state.requests=[];
  api.renderBacktrace();
  assert.deepEqual(Array.from(elements.traceRequest.children,option=>option.textContent),['No captured request'],'An empty choice says why it is off');
  assert.equal(elements.traceRequest.disabled,true);
  state.requests=native;
  api.renderBacktrace();
  assert.deepEqual(Array.from(elements.traceRequest.children,option=>option.value),['',native[0].id],
    'The native row is a Flow request choice, under a placeholder while none is chosen');
  assert.equal(elements.traceRequest.children[0].textContent,'Choose a request to trace');
  assert.equal(elements.traceRequest.disabled,false);
  assert.equal(elements.traceEmptyTitle.textContent,'Choose a captured request');
  state.selectedRequestId=native[0].id;
  api.renderBacktrace();
  assert.equal(elements.traceLoad.disabled,false);
  assert.equal(api.requestTraceRoot(native[0]),started,'Use the browser start, not the renderer id');
  await api.refreshOriginTrace();
  assert.equal(reads.length,1);assert.equal(reads[0].pathname,'/api/origin-trace');
  assert.deepEqual(Object.fromEntries(reads[0].searchParams),{
    request_id:'200',session_id:'11',root_process_id:'23',root_sequence_number:'52'});
  assert.equal(state.originTraceStatus,'ready');
  assert.equal(state.originTrace.steps[1].relation,'request_initiator');
  assert.equal(elements.traceContent.hidden,false);
  // A live row whose observations carry no request id has no exact trace root.
  const unrooted={...native[0],id:'native-unrooted',events:native[0].events.map(value=>({...value,request_id:'0'}))};
  state.requests=[...native,unrooted];state.selectedRequestId=unrooted.id;
  api.renderBacktrace();
  assert.equal(api.requestTraceRoot(unrooted),null);
  assert.equal(api.originTraceSelection(),null);
  assert.equal(elements.traceLoad.disabled,true,'A row without an exact root must not enable a trace');
  await api.refreshOriginTrace();
  assert.equal(reads.length,1,'An unrooted selection must not query any native root');
  assert.equal(elements.traceContent.hidden,true,'Do not show the previous request trace for another row');
  // The picker tells requests to one target apart: by the renderer request that
  // made each, else by the browser's own request, else by the record it starts at.
  const same=(id,events)=>({...native[0],id,events});
  const browserOnly=(request_id,sequence_number)=>({...started,initiator_process_id:0,initiator_request_id:0,request_id,sequence_number});
  state.requests=[native[0],same('renderer-92',[{...initiated,request_id:92}]),same('browser-201',[browserOnly('201','60')]),
    same('browser-202',[browserOnly('202','61')]),same('browser-202-again',[browserOnly('202','75')]),
    {...same('elsewhere',[browserOnly('300','80')]),path:'https://elsewhere.invalid/'}];
  state.selectedRequestId=native[0].id;
  api.renderBacktrace();
  const target=`${native[0].method} ${native[0].path}`, texts=Array.from(elements.traceRequest.children,option=>option.textContent);
  assert.deepEqual(texts,[`${target} \u00b7 #${api.rendererRequestOf(native[0]).request}`,`${target} \u00b7 #92`,`${target} \u00b7 browser request 201`,
    `${target} \u00b7 browser request 202 \u00b7 record 23:61`,`${target} \u00b7 browser request 202 \u00b7 record 23:75`,'POST https://elsewhere.invalid/'],
    'No two choices read alike, and a target asked for once keeps its plain text');
  assert.equal(elements.backtraceSubtitle.textContent,target,'The card names the request, traced or not');
  // `monotonic_time_ns` proximity is a third, weaker confidence class. It must
  // read as its own class everywhere, stay out of coverage, and never stand in
  // for an identity predecessor.
  const classes=['observed','correlated','time_adjacent'].map(confidence=>api.traceLinkClass({confidence}));
  assert.equal(new Set(classes.map(entry=>entry.label)).size,3,'Each confidence class needs its own row label');
  assert.equal(new Set(classes.map(entry=>entry.style)).size,3,'Each confidence class needs its own row style');
  assert.doesNotMatch(classes[2].label,/recorded|link/i,'Timestamp proximity must not read as a recorded link');
  assert.match(classes[2].detail,/[Nn]ot a predecessor/,'The inspector must say proximity is not a predecessor');
  const adjacentStep={...trace.steps[1],operation:'request_initiated',
    event:{session_id:'11',process_id:17,sequence_number:'41'},
    relation:'temporal_adjacency',confidence:'time_adjacent'};
  const adjacentTrace={...trace,steps:[trace.steps[0],adjacentStep],
    gaps:[{reason:'no_predecessor',after_step:0,detail:'No earlier observed relationship reaches this event.'}],
    coverage:{linked_steps:0,observed_links:0,correlated_links:0,time_adjacent_links:1,gap_count:1,percent:0}};
  assert(api.isOriginTraceResponse(adjacentTrace),'A declared time-adjacent step must pass the production contract');
  // A version 1 document written before the field existed omits it and holds
  // no adjacent row, so it stays readable.
  const {time_adjacent_links:_omitted,...legacyCoverage}=trace.coverage;
  assert(api.isOriginTraceResponse({...trace,coverage:legacyCoverage}),'A version 1 document without time_adjacent_links must still pass');
  const {time_adjacent_links:_dropped,...uncountedCoverage}=adjacentTrace.coverage;
  const rejected={
    'its count is omitted':{...adjacentTrace,coverage:uncountedCoverage},
    'its count is not an integer':{...adjacentTrace,coverage:{...adjacentTrace.coverage,time_adjacent_links:null}},
    'counted as an identity link':{...adjacentTrace,coverage:{...adjacentTrace.coverage,linked_steps:1,observed_links:1,time_adjacent_links:0}},
    'relation without its confidence':{...adjacentTrace,steps:[adjacentTrace.steps[0],{...adjacentStep,confidence:'correlated'}]},
    'confidence without its relation':{...adjacentTrace,steps:[adjacentTrace.steps[0],{...adjacentStep,relation:'request_initiator'}]},
    'replacing the gap it failed to close':{...adjacentTrace,gaps:[],coverage:{...adjacentTrace.coverage,gap_count:0}},
    'continuing past the adjacency row':{...adjacentTrace,steps:[adjacentTrace.steps[0],adjacentStep,trace.steps[1]],
      coverage:{...adjacentTrace.coverage,linked_steps:1,correlated_links:1}}
  };
  for(const [reason,body] of Object.entries(rejected)) {
    assert(!api.isOriginTraceResponse(body),`Proximity must be refused when ${reason}`);
  }
  state.requests=native;state.selectedRequestId=native[0].id;
  state.originTrace=adjacentTrace;state.originTraceKey=api.originTraceSelection().key;
  rendered.length=0;
  api.renderBacktrace();
  assert.deepEqual(rendered.map(model=>model.confidence),
    [api.traceLinkClass({confidence:'observed'}).label,'Gap',classes[2].label],
    'The adjacency row renders after the gap it did not close, in its own class');
  assert.match(rendered[2].kind,/[Nn]o recorded link/,'The adjacency row must name itself as having no recorded link');
  assert.match(elements.coverageValue.textContent,/0% trace coverage/,'Proximity must not move the coverage percentage');
  assert.match(elements.coverageValue.textContent,/1 time-adjacent record, excluded from coverage/);
  assert.match(elements.coverageValue.title,/weaker correlation class/);
  console.log('PASS retained native Traffic row → Flow request choice → exact session/process/sequence query; unrooted rows stay unavailable; monotonic_time_ns proximity reports as its own weaker class and stays out of coverage (production functions, not rendered QA)');
}

// Exercise the actual shared-shell switch, rather than a navigation stub.
// Every workspace is a direct sidebar entry: nothing waits behind a menu, and
// Cmd/Ctrl + digit follows the visible order.
// Back and Forward call a workspace what the sidebar calls it, so a new or a
// renamed entry needs no second list.
export async function checkWorkspaceNames(root, source) {
  const html=await readFile(join(root,'apps/research-ui/index.html'),'utf8');
  const labels=new Map([...html.matchAll(/<button class="nav-button"[^>]*data-screen="([^"]+)"[^>]*aria-label="([^"]+)"/g)].map(match=>[match[1],match[2]]));
  const headings=new Map(html.split(/<section id="screen-/).slice(1).map(part=>[part.slice(0,part.indexOf('"')),part.match(/<h1[^>]*>([^<]+)</)?.[1]]));
  // The document as index.html writes it, for the two reads the name makes.
  const document={querySelector(selector) {
    const entry=selector.match(/^\.primary-nav \.nav-button\[data-screen="([^"]+)"\]$/)?.[1],heading=selector.match(/^#screen-(\S+) h1$/)?.[1];
    assert(entry||heading,selector);
    if(entry) return labels.has(entry)?{getAttribute:name=>name==='aria-label'?labels.get(entry):null}:null;
    return headings.get(heading)?{textContent:headings.get(heading)}:null;
  }};
  const start=source.indexOf('const investigationName =');
  const nameOf=runInNewContext(`${source.slice(start,source.indexOf('const investigationScreen',start))};investigationName`,{document});
  assert(labels.size>=9);
  for(const [screen,label] of labels) assert.equal(nameOf(screen),label);
  assert.equal(nameOf('tools'),'Tools');assert.equal(nameOf('backend'),'Backend');
  for(const screen of headings.keys()) assert.notEqual(nameOf(screen),'workspace',`${screen} has a name`);
  console.log('PASS Back and Forward name every workspace as the sidebar does (index.html; not rendered QA)');
}

export async function checkSidebarNavigation(root) {
  const app=await readResearchUiApp(root);
  const source=app.slice(app.indexOf('      function showScreen('),app.indexOf('      function enableTabKeyboardNavigation('))+
    app.slice(app.indexOf('      const screenMainControls ='),app.indexOf('      // A menu made of <details>.'))+
    app.slice(app.indexOf('      // Evidence times are relative to the store'),app.indexOf('      async function refresh()'));
  const html=await readFile(join(root,'apps/research-ui/index.html'),'utf8');
  const sidebar=html.slice(html.search(/<aside\b[^>]*class="sidebar"/),html.indexOf('</aside>'));
  const nav=sidebar.slice(sidebar.indexOf('<nav class="primary-nav"'),sidebar.indexOf('</nav>'));
  assert(nav,'The sidebar must hold the workspace navigation');
  assert.doesNotMatch(html+app,/advanced-navigation|advanced-items/,'No workspace may hide behind an Advanced menu');
  assert.doesNotMatch(sidebar,/<details\b/,'Sidebar entries are always visible');
  const entries=[...nav.matchAll(/<button\b[^>]*>/g)].map(match=>match[0]);
  const order=['traffic','sources','vm','signals','backtrace','backend','api-collection','analyst','tools'];
  assert.deepEqual(entries.map(entry=>entry.match(/data-screen="([^"]+)"/)?.[1]),order,'Every workspace has one direct entry, in sidebar order');
  entries.forEach((entry,index)=>{
    assert.match(entry,/class="nav-button"/,'Workspace entries share navigation focus semantics');
    assert.match(entry,/type="button"/);
    assert.match(entry,/aria-label="[^"]+"/,'The icon rail keeps an accessible name when labels are hidden');
    assert(entry.includes(`aria-keyshortcuts="Meta+${index+1} Control+${index+1}"`),`${order[index]} advertises its position shortcut`);
  });
  const vmEntry=entries.find(entry=>entry.includes('id="nav-vm-workspace"'));
  assert(vmEntry,'VM workspace must have a primary entry');
  assert.equal((html.match(/id="nav-vm-workspace"/g)||[]).length,1);
  const names=[...order,'evidence'];
  const focused=[],frames=[];let current='traffic';
  const document={activeElement:null};
  const buttons=order.map(name=>({
    dataset:{screen:name},classList:{contains:value=>value==='nav-button'},closest:()=>null,
    focus(){document.activeElement=this;},setAttribute(key,value){this[key]=value;},removeAttribute(key){delete this[key];},
  }));
  const screens=names.map(name=>({id:`screen-${name}`,hidden:name!=='traffic'}));
  document.getElementById=id=>screens.find(screen=>screen.id===id)??null;
  const destination={tabIndex:0,closest:()=>null,getClientRects:()=>[{}],focus(){document.activeElement=this;focused.push('destination');}};
  document.querySelectorAll=selector=>selector==='.screen'?screens:selector==='.nav-button'?buttons:[];
  document.querySelector=()=>destination;
  const noop=()=>{};
  const context={document,state:{requests:[],selectedRequestId:null,originTraceStatus:'idle'},investigationRevision:0,
    investigationBeforeScreen:name=>{current=name;},investigationScreen:()=>current,
    evidencePackagePanel:{setVisible:noop},sourceFactsPanel:{cancel:noop},float32Panel:{cancel:noop},
    evidenceWorkspace:{setVisible:noop},retireCanvasPreviews:noop,
    requestAnimationFrame:callback=>frames.push(callback),selectedSource:()=>null,
    holdRequestRowFocus:id=>focused.push(`row ${id}`),
    elements:{requestRows:{contains:node=>node?.id==='row in the list'},requestFilter:destination}};
  for(const name of ['renderRequests','updateSelectionSummary','renderInspector','renderFingerprintActivity','renderBacktrace','renderApiCollection','refreshApiCollection','renderLocalAnalyst','refreshLocalAnalyst','renderTools','refreshDecoderEngine','renderSources','renderVmLab'])context[name]=noop;
  const analyses=[];context.followVmAnalysis=now=>{analyses.push([current,now]);};
  const {showScreen,openWorkspaceByKeyboard}=runInNewContext(source+';({showScreen,openWorkspaceByKeyboard})',context);
  const flush=()=>{for(const callback of frames.splice(0))callback();};
  for(const name of ['traffic','backtraces','sources','tools','sources','backtrace','traffic','evidence','vm','analyst','api-collection','signals']) {
    showScreen(name);flush();
    assert.deepEqual(analyses.splice(0),['vm','analyst'].includes(name)?[[name,true]]:[],'Only the screens that show the VM analysis read it as they open');
    assert.equal(screens.filter(screen=>!screen.hidden).length,1);
    const currentButtons=buttons.filter(button=>button['aria-current']==='page');
    assert.equal(currentButtons.length,1,'Exactly one workspace entry is current');
    assert.equal(currentButtons[0].dataset.screen,name==='backtraces'||name==='evidence'?'backtrace':name);
  }
  for(const button of buttons){
    document.activeElement=button;focused.length=0;
    showScreen(button.dataset.screen,button);flush();
    assert.equal(document.activeElement,button,`${button.dataset.screen}: a sidebar choice keeps its own focus`);
    assert.deepEqual(focused,[]);
  }
  document.activeElement=null;focused.length=0;
  showScreen('tools');flush();
  assert.deepEqual(focused,['destination'],'Linked navigation still moves focus to the destination');
  // Traffic: the selected row takes the keyboard, mounted or not, unless the
  // filter hides it or a citation already put the keyboard on the list.
  const linkToTraffic=(selected,position,active=null)=>{
    Object.assign(context.state,{selectedRequestId:selected,trafficRenderedView:{positionOf:()=>position}});
    document.activeElement=active;focused.length=0;showScreen('tools');flush();focused.length=0;document.activeElement=active;
    showScreen('traffic');flush();return [...focused];
  };
  assert.deepEqual(linkToTraffic(null,null),['destination'],'With nothing selected Traffic starts at its filter');
  assert.deepEqual(linkToTraffic('a',900),['row a'],'A selected row outside the mounted rows takes the keyboard');
  assert.deepEqual(linkToTraffic('a',undefined),['row a'],'So does one the index has not placed yet');
  assert.deepEqual(linkToTraffic('a',null),['destination'],'One the filter hides cannot');
  assert.deepEqual(linkToTraffic(null,null,{id:'row in the list'}),[],'A citation keeps the keyboard on the list');

  // A workspace opened by its shortcut or in the palette takes the keyboard:
  // Traffic as above, a screen with a main control there, and any other at its
  // first control that can be used. The screen already open keeps its focus.
  const control=(name,usable={})=>({name,tabIndex:0,closest:()=>null,disabled:false,getClientRects:()=>[{}],...usable,focus(){document.activeElement=this;focused.push(name);}});
  const controls=[control('roving tab',{tabIndex:-1}),control('disabled',{disabled:true}),control('hidden',{getClientRects:()=>[]}),control('first control'),control('second control')];
  for(const screen of screens)Object.assign(screen,{contains:node=>node?.screen===screen.id,querySelectorAll:()=>controls});
  for(const button of buttons)button.click=()=>showScreen(button.dataset.screen,button);
  const mainControls=runInNewContext(`(()=>{${source};return screenMainControls;})()`,context);
  const markup=name=>html.slice(html.indexOf(`<section id="screen-${name}"`),html.indexOf('</section>\n\n          <section id="screen-',html.indexOf(`<section id="screen-${name}"`)));
  for(const [name,selectors] of Object.entries(mainControls)){
    assert(names.includes(name),`${name} is a screen`);
    // The last one is always on the page, so the screen always has one.
    const [,kind,value]=/^([#.])([\w-]+)/.exec(selectors.at(-1));
    assert(markup(name).includes(kind==='#'?`id="${value}"`:`class="${value}`),`${name} holds ${selectors.at(-1)}`);
  }
  // Only the last of a screen's main controls is shown here, so the ones before
  // it that are missing or cannot be used are passed over.
  document.querySelector=selector=>{
    const [,name,rest]=/^#screen-([\w-]+)(?: (.+))?$/.exec(selector)??[];
    if(!rest)return screens.find(screen=>`#${screen.id}`===selector)??null;
    assert(mainControls[name].includes(rest));
    return rest===mainControls[name].at(-1)?destination:control('passed over',{getClientRects:()=>[]});
  };
  const byKeyboard=(name,selected=null,active=buttons[0])=>{
    Object.assign(context.state,{selectedRequestId:selected,trafficRenderedView:{positionOf:()=>0}});document.activeElement=active;focused.length=0;
    openWorkspaceByKeyboard(buttons.find(button=>button.dataset.screen===name));flush();
    assert.equal(current,name);return [...focused];
  };
  for(const name of order)assert.deepEqual(byKeyboard(name),[name==='traffic'||mainControls[name]?'destination':'first control'],`${name} takes the keyboard`);
  assert.deepEqual(byKeyboard('traffic','a'),['row a'],'Traffic continues on the selected request');
  const inside={screen:'screen-traffic',closest:()=>null};
  assert.deepEqual(byKeyboard('traffic','a',inside),[],'The screen that is open keeps the focus it has');assert.equal(document.activeElement,inside);
  assert.deepEqual(byKeyboard('tools',null,inside),['destination'],'Focus in the screen that is left does not count');

  // The production shortcut listener, with only the event target faked.
  const start=app.indexOf('      // Cmd/Ctrl + 1-9 opens the sidebar workspace');
  const shortcut=app.slice(start,app.indexOf('\n      });\n',start)+'\n      });\n'.length);
  assert(start>=0,'Missing workspace shortcut listener');
  let listener=null,modal=false;const clicks=[];
  const shortcutButtons=order.map(name=>({dataset:{screen:name},disabled:false}));
  runInNewContext(shortcut,{openWorkspaceByKeyboard:entry=>clicks.push(entry.dataset.screen),document:{addEventListener:(type,callback)=>{assert.equal(type,'keydown');listener=callback;},
    querySelector:selector=>selector==='dialog:modal'&&modal?{}:null,
    querySelectorAll:selector=>{assert.equal(selector,'.primary-nav .nav-button[data-screen]');return shortcutButtons;}}});
  const press=init=>{const event={metaKey:false,ctrlKey:false,altKey:false,shiftKey:false,repeat:false,prevented:false,
    preventDefault(){this.prevented=true;},...init};listener(event);return event.prevented;};
  order.forEach((name,index)=>{
    clicks.length=0;
    assert.equal(press({metaKey:true,code:`Digit${index+1}`}),true);assert.deepEqual(clicks,[name]);
    clicks.length=0;
    assert.equal(press({ctrlKey:true,code:`Digit${index+1}`}),true);assert.deepEqual(clicks,[name]);
  });
  clicks.length=0;
  for(const init of [{metaKey:true,code:'Digit0'},{code:'Digit1'},{metaKey:true,shiftKey:true,code:'Digit1'},
    {metaKey:true,altKey:true,code:'Digit1'},{metaKey:true,repeat:true,code:'Digit1'},{metaKey:true,code:'KeyJ'}])
    assert.equal(press(init),false,`Ignored: ${JSON.stringify(init)}`);
  modal=true;assert.equal(press({metaKey:true,code:'Digit2'}),false,'A modal dialog keeps the keyboard');modal=false;
  shortcutButtons[1].disabled=true;assert.equal(press({metaKey:true,code:'Digit2'}),false);
  assert.deepEqual(clicks,[],'Ignored shortcuts never open a screen or move focus');
  // The production sidebar controller: a remembered collapse on wide windows,
  // a forced rail with a temporary slide-out on narrow ones.
  const modeStart=app.indexOf('      // Sidebar mode.');
  assert(modeStart>=0,'Missing sidebar mode controller');
  const modeSource=app.slice(modeStart,app.indexOf('\n      })();\n',modeStart)+'\n      })();\n'.length);
  assert.match(sidebar,/id="sidebar-toggle"[^>]*aria-controls="sidebar"/,'The toggle is a visible sidebar control');
  const sidebarMode=(stored,narrowAtStart)=>{
    const listeners={},store=new Map(stored?[['reb-sidebar',stored]]:[]);let media=null;
    const element=()=>({dataset:{},attributes:{},listeners:{},setAttribute(key,value){this.attributes[key]=value;},addEventListener(type,fn){this.listeners[type]=fn;},focus(){focus.at=this;}});
    const focus={at:null},app=element(),toggle=element(),aside=element();let modal=false;
    const inside=new Set([aside,toggle]);aside.contains=node=>inside.has(node);
    const doc={querySelector:selector=>({'.app':app,'#sidebar':aside,'#sidebar-toggle':toggle})[selector]??(selector==='dialog:modal'&&modal?{}:null),
      addEventListener:(type,fn)=>{(listeners[type]??=[]).push(fn);}};
    const win={matchMedia:query=>{assert.equal(query,'(max-width: 1099px)');media={matches:narrowAtStart,addEventListener:(type,fn)=>{media.change=fn;}};return media;}};
    const fire=(type,init)=>{const event={target:init.target??{closest:()=>null},prevented:false,preventDefault(){this.prevented=true;},metaKey:false,ctrlKey:false,altKey:false,shiftKey:false,repeat:false,...init};for(const fn of listeners[type]??[])fn(event);return event.prevented;};
    runInNewContext(modeSource,{document:doc,window:win,localStorage:{getItem:key=>store.get(key)??null,setItem:(key,value)=>store.set(key,value)}});
    return {app,toggle,aside,store,focus,fire,setModal:value=>{modal=value;},resize:matches=>{media.matches=matches;media.change();},
      click:target=>{toggle.listeners.click?.({target});}};
  };
  let shell=sidebarMode(null,false);
  assert.equal(shell.app.dataset.sidebar,'expanded');assert.equal(shell.toggle.attributes['aria-expanded'],'true');assert.equal(shell.toggle.attributes['aria-label'],'Collapse sidebar');
  shell.click();assert.equal(shell.app.dataset.sidebar,'rail');assert.equal(shell.store.get('reb-sidebar'),'collapsed');
  assert.equal(shell.toggle.attributes['aria-expanded'],'false');assert.equal(shell.toggle.attributes['aria-label'],'Expand sidebar');
  assert.equal(shell.fire('keydown',{metaKey:true,code:'KeyB'}),true);assert.equal(shell.app.dataset.sidebar,'expanded');assert.equal(shell.store.get('reb-sidebar'),'expanded');
  const field={closest:selector=>selector.includes('textarea')?field:null};
  for(const init of [{ctrlKey:true,code:'KeyB',target:field},{metaKey:true,shiftKey:true,code:'KeyB'},{metaKey:true,altKey:true,code:'KeyB'},{metaKey:true,repeat:true,code:'KeyB'},{code:'KeyB'},{metaKey:true,code:'KeyJ'}])
    assert.equal(shell.fire('keydown',init),false,`Ignored: ${JSON.stringify(init)}`);
  shell.setModal(true);assert.equal(shell.fire('keydown',{ctrlKey:true,code:'KeyB'}),false,'A modal dialog keeps the keyboard');shell.setModal(false);
  assert.equal(shell.app.dataset.sidebar,'expanded');
  assert.equal(sidebarMode('collapsed',false).app.dataset.sidebar,'rail','The collapse is remembered');
  shell=sidebarMode('expanded',true);
  assert.equal(shell.app.dataset.sidebar,'rail','Narrow windows always start on the rail');
  shell.click();assert.equal(shell.app.dataset.sidebar,'peek');assert.equal(shell.store.get('reb-sidebar'),'expanded','A slide-out is not a saved preference');
  shell.fire('pointerdown',{target:shell.aside});assert.equal(shell.app.dataset.sidebar,'peek','Pointers inside keep the slide-out');
  shell.fire('pointerdown',{target:{}});assert.equal(shell.app.dataset.sidebar,'rail','An outside pointer closes it');
  shell.click();assert.equal(shell.fire('keydown',{key:'Escape'}),true);assert.equal(shell.app.dataset.sidebar,'rail');assert.equal(shell.focus.at,shell.toggle,'Escape returns focus to the toggle');
  shell.click();shell.aside.listeners.click({target:{closest:selector=>selector.includes('.nav-button')?{}:null}});assert.equal(shell.app.dataset.sidebar,'rail','Choosing a workspace closes it');
  shell.click();shell.resize(false);assert.equal(shell.app.dataset.sidebar,'expanded','Widening drops the slide-out and restores the saved mode');
  shell.resize(true);assert.equal(shell.app.dataset.sidebar,'rail');
  assert.equal(shell.fire('keydown',{key:'Escape'}),false,'Escape is left alone without a slide-out');
  console.log('PASS sidebar lists every workspace directly in shortcut order, one current entry, focus kept on sidebar choices and moved for links, shortcuts and the palette, Cmd/Ctrl + digit guards, remembered collapse and narrow slide-out (production functions, not rendered QA)');
}

export function investigationFixture(base) {
  const event={protocol_version:2,session_id:'11',process_id:17,thread_id:1,sequence_number:'41',monotonic_time_ns:'1000000',navigation_id:'13',frame_id:'17',artifact_id:'7',parent_event_id:'0',request_id:'91',category:'network',type:'request_started',payload_size:Buffer.byteLength('POST fixture.invalid'),payload_encoding:'hex',payload:Buffer.from('POST fixture.invalid').toString('hex'),initiator_request_id:0,initiator_process_id:0,resource_type:13,flags:0,status_code:0,error_code:0,encoded_data_length:'0',decoded_body_length:'0',payload_truncated:false};
  const trace={contract_version:1,document_kind:'origin-trace',request_id:'91',status:'partial',steps:[{event:{session_id:'11',process_id:17,sequence_number:'41'},monotonic_time_ns:'1000000',frame_id:'17',artifact_id:'7',request_id:'91',category:'network',operation:'request_started',relation:'trace_target',confidence:'observed',value:'POST fixture.invalid'}],gaps:[{reason:'no_predecessor',after_step:0,detail:'No earlier relationship was retained in this synthetic investigation.'}],artifacts:[],coverage:{linked_steps:0,observed_links:0,correlated_links:0,time_adjacent_links:0,gap_count:1,percent:0}};
  const fixture={...base,event,trace,traceMode:'ready',artifactMode:'ready',tracePending:[],calls:[],session:'11'};
  fixture.handle=async(request,response)=>{
    const url=new URL(request.url,'http://127.0.0.1');fixture.calls.push({path:url.pathname,method:request.method||'GET'});
    if(fixture.calls.length>1024)fixture.calls.shift();
    const json=value=>{if(!response.destroyed){response.writeHead(200,{'Content-Type':'application/json'});response.end(JSON.stringify(value));}};
    if(url.pathname==='/api/events'){json({count:1,events:[{...event,session_id:fixture.session}],capture_mode:'live',broker_connected:true});return true;}
    if(url.pathname==='/api/artifacts'){const artifacts=fixture.artifactMode==='missing'?base.artifacts.filter(item=>item.artifact_id!=='7'):fixture.artifactMode==='ambiguous'?[...base.artifacts,base.artifacts[0]]:base.artifacts;json({count:artifacts.length,artifacts});return true;}
    if(url.pathname==='/api/origin-trace'){
      if(fixture.traceMode==='pending')await new Promise(resolve=>fixture.tracePending.push(resolve));
      json(fixture.traceMode==='foreign'?{...trace,steps:[{...trace.steps[0],event:{...trace.steps[0].event,session_id:'99'}}]}:trace);return true;
    }
    return base.handle(request,response);
  };
  fixture.releaseTrace=()=>{for(const done of fixture.tracePending.splice(0))done();};
  fixture.release=()=>{fixture.releaseTrace();base.release();};
  return fixture;
}

// These regressions exercise the production navigation and selection functions,
// including the independently reproduced same-workspace and retained-root races.
async function checkInvestigationReturns(root) {
  const app=await readResearchUiApp(root);
  const nav=await readFile(join(root,'apps/research-ui/investigation_navigation.js'),'utf8');
  const section=(a,b)=>{const start=app.indexOf(a),end=app.indexOf(b,start+1);assert(start>=0&&end>start,`Missing retained app boundary: ${a} → ${b}`);return app.slice(start,end);};
  const selection=section('      function selectRequest(', '      function moveRequestSelection(');
  // The production Sources exclusion rule runs with selectArtifact.
  const artifactSelection=section('      function isSourceArtifact(', '      function sourceIsCurrent(')+
    section('      function sourceArtifactIdentityMatches(', '      function closeSource(');
  const rootFunction=section('      function requestTraceRoot(', '      function requestSignalProfileSelection(');
  const traceSelection=section('      function originTraceSelection(', '      async function refreshOriginTrace(');
  const traceReader=section('      async function refreshOriginTrace(', '      function traceStepDetails(');
  function setup() {
    let screen='sources', traceReads=0, cancelled=0;
    const raf=[], focused=[], sourceReads=[], renders=[];
    const pane={id:'pane',scrollTop:0,scrollLeft:0,focus(){focused.push('pane');},matches:s=>s==='#pane'};
    const trigger={id:'source-trigger',focus(){focused.push('source-trigger');}};
    const back={focus(){focused.push('back');}};
    const rootNode={id:'screen-sources',dataset:{},scrollTop:0,scrollLeft:0,contains:()=>true,matches:s=>s==='#screen-sources',querySelector:s=>s==='#pane'?pane:s==='#source-trigger'?trigger:null,querySelectorAll:()=>[pane]};
    const notice={textContent:''}, panel={dataset:{},querySelector:()=>({open:false})}, consolePanel={dataset:{}};
    const requests=[1,2].map(n=>({id:`request-${n}`,origin:'live',operation:'request_started',events:[{session_id:'11',process_id:17,sequence_number:String(n),request_id:String(n),type:'request_started'}]}));
    const artifacts=[7,8].map(n=>({session_id:'11',artifact_id:String(n),sha256:'a'.repeat(64),byte_size:100,kind:'javascript'}));
    const state={requests,artifacts,selectedRequestId:'request-2',selectedArtifactId:'7',originTrace:{steps:[]},originTraceGeneration:0,signalProfileGeneration:0,decoderSteps:[],openArtifactIds:[],inspectorTab:'evidence',fieldTab:'body',sourceFormatted:false,sourceDeobfuscated:false,sourceWasm:false};
    const globals={state,CSS:{escape:s=>s},Promise,URLSearchParams,AbortController,TextDecoder,setTimeout,clearTimeout,location:{protocol:'http:'},
      sourceFactsReadBytes:async response=>new TextEncoder().encode(JSON.stringify(await response.json())),
      document:{activeElement:trigger,querySelector:s=>s==='.screen:not([hidden])'?{id:`screen-${screen}`}:s==='#investigation-notice'?notice:s==='#investigation-navigation'?panel:s==='#investigation-back'?back:s.startsWith('#screen-')?rootNode:s==='#console-experiment-traffic'?consolePanel:null},
      requestAnimationFrame:fn=>raf.push(fn),integerText:(e,k)=>String(e[k]),sourceFactsPanel:{navigate:()=>null,cancel:()=>{cancelled++;}},
      selectedSource:()=>state.artifacts.find(a=>a.artifact_id===state.selectedArtifactId),
      renderInspector(){},renderRequests(){},renderEvidence(){},renderBacktrace(){},refreshRequestSignalProfile(){},updateSelectionSummary(){},
      sourceIdentity:source=>JSON.stringify([source.session_id,source.artifact_id,source.sha256]),retireSourceAnalysis(){},renderSourceHealth(){},
      renderSources:()=>renders.push({id:state.selectedArtifactId,passive:run('investigationPassiveSource')}),loadArtifactContent:async artifact=>{sourceReads.push(artifact.artifact_id);},
      fieldSets:{body:[]},elements:{requestSearchScope:{value:'all'},prompt:{},sourceCodeWrap:{focus(){focused.push('code');}}},
      showScreen:name=>{screen=name;run('investigationBeforeScreen('+JSON.stringify(name)+')');},
      refreshOriginTrace:async()=>{traceReads++;state.originTrace={steps:[{event:state.requests.find(r=>r.id===state.selectedRequestId).events[0]}],gaps:[]};state.originTraceStatus='ready';state.originTraceKey=run('originTraceSelection().key');}};
    const context=createContext(globals);const run=code=>runInContext(code,context);
    run(rootFunction+'\n'+selection+'\n'+artifactSelection+'\n'+traceSelection+'\n'+nav);
    return {run,context,state,pane,raf,focused,notice,sourceReads,renders,setScreen:value=>{screen=value;},traceReads:()=>traceReads,cancelled:()=>cancelled,
      async flush(){await Promise.resolve();await Promise.resolve();for(const callback of raf.splice(0))callback();}};
  }
  const sourceEntry=t=>({screen:'sources',label:'Sources',artifact:t.run('investigationArtifactIdentity(state.artifacts[0])'),script:null,request:null,sourceRange:{start:1,end:3},sourceFormatted:false,sourceDeobfuscated:false,sourceWasm:false,focus:'#source-trigger',scroll:[{selector:'#pane',top:20,left:0}],notice:'original source'});
  for(const interaction of ['different-artifact','same-artifact-interaction']) {
    const t=setup();t.setScreen('tools');let resolve;t.context.sourceFactsPanel.navigate=()=>new Promise(done=>{resolve=done;});
    t.context.entry=sourceEntry(t);assert(t.run('restoreInvestigation(entry)'));t.pane.scrollTop=777;
    if(interaction==='different-artifact')t.state.selectedArtifactId='8';else t.run('retireInvestigationReturn()');
    resolve();await t.flush();assert.equal(t.pane.scrollTop,777);assert.deepEqual(t.focused,[]);
    if(interaction==='same-artifact-interaction')assert.equal(t.cancelled(),2);
  }
  {
    const t=setup();t.context.entry=t.run('investigationSnapshot()');assert(t.context.entry.scroll.some(item=>item.selector==='#pane'&&item.top===0));
    t.pane.scrollTop=777;assert(t.run('restoreInvestigation(entry)'));await t.flush();assert.equal(t.pane.scrollTop,0);
  }
  {
    const t=setup();t.setScreen('tools');t.context.entry={screen:'backtrace',label:'Backtrace',request:t.run('investigationRequestIdentity(state.requests[0])'),traceRow:'17:1',scroll:[],focus:null};
    assert(t.run('restoreInvestigation(entry)'));await t.flush();assert.equal(t.traceReads(),1);assert.equal(t.state.originTraceStatus,'ready');assert.equal(t.state.selectedTraceRow,'17:1');
  }
  {
    const t=setup();t.setScreen('tools');const rows=[17,18].map(process=>({id:'same',origin:'live',operation:'request_started',events:[{session_id:'11',process_id:process,sequence_number:'5',request_id:'91',type:'request_started'}]}));
    t.state.requests=rows;t.state.selectedRequestId=null;t.context.route={kind:'request',identity:t.run('investigationRequestIdentity(state.requests[1])')};
    assert.equal(t.run('openInvestigation(route)'),false);assert.equal(t.state.selectedRequestId,null);assert.match(t.notice.textContent,/disambiguate/);
    assert.equal(t.run('selectRequest("same", route.identity)'),false,'Actual selection boundary must retain the exact identity, not first-match an ID');
    assert.equal(t.state.selectedRequestId,null);
  }
  {
    // "Opened from ..." describes the screen it was shown on. A warning stays until something answers it.
    const t=setup();t.run('investigationNavigation={record(){}}');
    t.run("investigationNotice('Opened from Cross-references.')");t.run("investigationBeforeScreen('sources')");assert.equal(t.notice.textContent,'Opened from Cross-references.');
    t.run("investigationBeforeScreen('traffic')");assert.equal(t.notice.textContent,'');
    t.run("investigationNotice('This source is gone.','stale')");t.run("investigationBeforeScreen('tools')");assert.equal(t.notice.textContent,'This source is gone.');
  }
  {
    // A stale row id selects nothing and must not cancel the trace in flight.
    const t=setup();let aborted=0;t.state.originTraceController={abort(){aborted++;}};const generation=t.state.originTraceGeneration;
    t.run('selectRequest("request-gone")');
    assert.equal(aborted,0);assert.equal(t.state.originTraceGeneration,generation);assert.equal(t.state.selectedRequestId,'request-2');
  }
  {
    const t=setup();t.setScreen('tools');t.state.selectedArtifactId='8';t.context.route={kind:'artifact',identity:t.run('investigationArtifactIdentity(state.artifacts[0])')};
    assert(t.run('openInvestigation(route)'));assert.deepEqual(t.sourceReads,['7']);assert(t.renders.every(item=>item.id==='7'&&item.passive));
  }
  {
    const t=setup();t.state.originTrace={steps:[{event:t.state.requests[0].events[0]},{event:t.state.requests[1].events[0]}],gaps:[{after_step:0,reason:'missing_event',detail:'Original gap'}]};t.state.selectedTraceRow='gap:0:0';
    t.context.saved=t.run('investigationSelectedGap()');t.state.originTrace.steps.reverse();t.state.originTrace.gaps[0].after_step=1;
    assert.equal(t.run('investigationGapKey(saved)'),'gap:1:0');t.state.originTrace.gaps[0].detail='Different gap';assert.equal(t.run('investigationGapKey(saved)'),null);
    const dynamic={dataset:{},id:'',localName:'button'};t.context.dynamic=dynamic;t.context.owner={contains:()=>true,querySelectorAll:()=>[],querySelector:()=>null};
    assert.equal(t.run('investigationSelector(dynamic,owner,true)'),null,'Ordinal focus cannot target a different dynamic record');
  }
  {
    const t=setup();t.run(traceReader);const fixture=investigationFixture({handle:async()=>false,release(){}});
    t.context.isOriginTraceResponse=()=>true;
    const calls=[];
    t.context.fetch=async url=>{const query=new URL(url,'http://127.0.0.1').searchParams;calls.push(query);
      return {ok:true,status:200,headers:{get:()=>null},json:async()=>({...fixture.trace,steps:[{...fixture.trace.steps[0],event:{session_id:query.get('session_id'),process_id:17,sequence_number:'9007199254740993'}}]})};};
    // These IDs arrive as canonical JSON strings; unsafe JSON numbers cannot be recovered.
    for(const session of ['9007199254740992','9007199254740993','18446744073709551615']) {
      t.state.requests=[{id:'same',origin:'live',operation:'request_started',events:[{...fixture.event,session_id:session,sequence_number:'9007199254740993'}]}];t.state.selectedRequestId='same';
      await t.context.refreshOriginTrace();assert.equal(t.state.originTraceStatus,'ready');
      assert.equal(calls.at(-1).get('session_id'),session);assert.equal(calls.at(-1).get('root_sequence_number'),'9007199254740993');
    }
    for(const field of ['session_id','sequence_number','request_id']) {
      for(const invalid of [9007199254740992,'01','18446744073709551616',null]) {
        t.state.requests[0].events=[{...fixture.event,[field]:invalid}];
        assert.equal(t.run('originTraceSelection()'),null);await t.context.refreshOriginTrace();
      }
    }
    t.state.requests[0].events=[fixture.event];t.state.requests.push({...t.state.requests[0]});
    assert.equal(t.run('originTraceSelection()'),null);await t.context.refreshOriginTrace();
    assert.equal(calls.length,3,'Unsafe or ambiguous identities must never be sent');
  }
  for(const phase of ['fetch','body','304']) {
    const t=setup();t.run(traceReader);const fixture=investigationFixture({handle:async()=>false,release(){}});
    const request={id:'stable-row',origin:'live',operation:'request_started',events:[fixture.event]};t.state.requests=[request];t.state.selectedRequestId=request.id;
    t.state.originTrace=fixture.trace;t.state.originTraceKey=t.run('originTraceSelection().key');t.state.originTraceEtag='old';
    t.context.isOriginTraceResponse=()=>true;
    let release,bodyStarted=false;
    const response={ok:true,status:phase==='304'?304:200,headers:{get:()=>null},json:()=>{bodyStarted=true;return phase==='body'?new Promise(done=>{release=()=>done(fixture.trace);}):Promise.resolve(fixture.trace);}};
    t.context.fetch=()=>phase==='body'?Promise.resolve(response):new Promise(done=>{release=()=>done(response);});
    const pending=t.context.refreshOriginTrace();if(phase==='body'){for(let turn=0;turn<10&&!bodyStarted;turn++)await Promise.resolve();assert(bodyStarted);}
    t.state.requests=[{...request,events:[{...fixture.event,sequence_number:'42',type:'response_completed'}]}];release();await pending;
    assert.equal(t.state.originTrace,null);assert.equal(t.state.originTraceStatus,'error');assert.match(t.state.originTraceError,/selected request event changed/);
  }
  {
    const t=setup();t.run(traceReader);const fixture=investigationFixture({handle:async()=>false,release(){}});
    t.state.requests=[{id:'same',origin:'live',operation:'request_started',events:[fixture.event]}];t.state.selectedRequestId='same';
    t.context.isOriginTraceResponse=()=>true;const pending=[];let deadline;
    t.context.setTimeout=(callback,delay)=>{assert.equal(delay,10000);deadline=callback;return 1;};t.context.clearTimeout=()=>{};
    t.context.fetch=(url,{signal})=>new Promise((resolve,reject)=>{pending.push({resolve,signal});signal.addEventListener('abort',()=>reject(Object.assign(new Error('Aborted'),{name:'AbortError'})),{once:true});});
    const first=t.context.refreshOriginTrace(),firstController=t.state.originTraceController;
    const second=t.context.refreshOriginTrace();assert.equal(firstController.signal.aborted,true);await first;
    assert.equal(t.state.originTraceStatus,'loading');assert.equal(pending.length,2);
    pending[1].resolve({ok:true,status:200,headers:{get:()=>null},json:async()=>fixture.trace});await second;
    assert.equal(t.state.originTraceStatus,'ready');assert.equal(t.state.originTraceController,null);
    const timed=t.context.refreshOriginTrace();deadline();await timed;assert.equal(t.state.originTraceStatus,'error');assert.match(t.state.originTraceError,/timed out or was cancelled/);assert.equal(t.state.originTraceController,null);
  }
  {
    const event={session_id:'11',process_id:17,sequence_number:'42',request_id:'91',type:'response_completed'};
    const state={selectedRequestId:'same',selectedField:{path:'selected'},requests:[{id:'same',origin:'live',operation:'response_completed',events:[event]}],originTraceKey:'same:11:17:41',originTrace:{steps:[{event:{...event,sequence_number:'41'},monotonic_time_ns:'1',confidence:'observed',category:'network',operation:'request_started',frame_id:'1',request_id:'91',artifact_id:'7',value:'prior root'}],gaps:[]}};
    const node=()=>({children:[],setAttribute(){},append(...children){this.children.push(...children);},replaceChildren(...children){this.children=children;}});
    const elements={evidenceRows:node(),evidenceCount:node(),evidenceLinkCount:node()};
    const context=createContext({state,elements,evidencePackagePanel:{sync(){}},evidenceWorkspace:{sync(){}},sampleEvidence:[{value:'must not substitute sample data'}],document:{querySelectorAll:()=>[],querySelector:()=>({hidden:true}),createElement:node},integerText:(event,key)=>String(event[key]),formatMilliseconds:String,renderBacktrace(){}});
    runInContext(nav.slice(nav.indexOf('const investigationId ='),nav.indexOf('function investigationEventIdentity('))+'\n'+rootFunction+'\n'+section('      function renderEvidence(', '      async function refreshOriginTrace('),context);
    context.renderEvidence();assert.equal(elements.evidenceRows.children.length,0);assert.equal(elements.evidenceLinkCount.textContent,'0','Completed stale trace cannot become an Evidence count');
    state.originTrace=null;context.renderEvidence();assert.equal(elements.evidenceRows.children.length,0,'Live requests never fall back to sample evidence');
  }
  // The real shell changes screens synchronously, but return focus belongs to
  // its guarded animation frame. Screen arrival alone is not a focus receipt.
  for(const interruption of [null,'interaction','identity']) {
    const frames=[],document={activeElement:null};
    const trigger={id:'trace-origin',focus(){document.activeElement=this;}};
    const back={id:'investigation-back',classList:{contains:()=>false},focus(){document.activeElement=this;}};
    const row={dataset:{requestId:'native'},focus(){document.activeElement=this;}};
    const screens=['traffic','backtrace'].map(name=>({id:`screen-${name}`,hidden:name!=='backtrace',dataset:{},
      contains:node=>name==='traffic'&&node===trigger,querySelector:s=>s==='#trace-origin'?trigger:null,querySelectorAll:()=>[]}));
    const notice={textContent:''},bar={dataset:{},querySelector:()=>({open:false})},consolePanel={dataset:{}};
    const request={id:'native',origin:'live',operation:'request_started',events:[{session_id:'11',process_id:17,sequence_number:'41',request_id:'91',type:'request_started'}]};
    const state={requests:[request],selectedRequestId:'native',inspectorTab:'evidence',fieldTab:'body',originTraceStatus:'ready',decoderSteps:[]};
    const noop=()=>{};
    document.querySelector=s=>s==='.screen:not([hidden])'?screens.find(screen=>!screen.hidden):s==='#investigation-back'?back:s==='#investigation-notice'?notice:s==='#investigation-navigation'?bar:s==='#console-experiment-traffic'?consolePanel:screens.find(screen=>'#'+screen.id===s)??null;
    document.querySelectorAll=s=>s==='.screen'?screens:[];
    document.getElementById=id=>screens.find(screen=>screen.id===id)??null;
    const context=createContext({document,state,CSS:{escape:s=>s},Promise,requestAnimationFrame:fn=>frames.push(fn),integerText:(e,k)=>String(e[k]),
      selectedSource:()=>null,sourceFactsPanel:{cancel:noop},float32Panel:{cancel:noop},evidenceWorkspace:{setVisible:noop},retireCanvasPreviews:noop,
      renderRequests:noop,updateSelectionSummary:noop,renderInspector:noop,fieldSets:{body:[]},holdRequestRowFocus:()=>row.focus(),elements:{requestRows:{contains:()=>false},requestFilter:row}});
    const run=code=>runInContext(code,context);
    run(rootFunction+'\n'+nav+'\n'+section('      function showScreen(', '      function enableTabKeyboardNavigation(')+section('      const screenMainControls =', '      // A menu made of <details>.')+section('      // Evidence times are relative to the store', '      async function refresh()'));
    context.entry={screen:'traffic',label:'Requests',request:run('investigationRequestIdentity(state.requests[0])'),inspectorTab:'evidence',fieldTab:'body',fieldPath:'',focus:'#trace-origin',scroll:[]};
    document.activeElement=back;
    assert(run('restoreInvestigation(entry)'));
    assert.equal(run('investigationScreen()'),'traffic','The screen arrives before the deferred return focus');
    assert.equal(document.activeElement,back,'An immediate screen-only assertion reproduces the CI pre-frame focus');
    await Promise.resolve();await Promise.resolve();
    assert.equal(frames.length,2,'Both production shell and exact-return focus are deferred');
    if(interruption==='interaction')run('retireInvestigationReturn()');
    if(interruption==='identity')state.requests=[{...request,events:[{...request.events[0],session_id:'12'}]}];
    for(const frame of frames.splice(0))frame();
    if(!interruption)assert.equal(document.activeElement,trigger,'Settled exact return restores the original trigger');
    else assert.notEqual(document.activeElement,trigger,'A newer interaction or replaced identity must prevent stale trigger focus');
  }
  console.log('PASS investigation screen-before-focus counterexample, real shell/return frame ordering, settled trigger and interruption/identity guards (production functions, not rendered QA)');
  console.log('PASS production return ownership, zero scroll, exact trace reread, stable gap/focus identity, actual request-ID collision guard, original-only source pivot and fetch/body/304 retained-root races (not rendered QA)');
}

// Receiving Collection controller stays authoritative for draft guards and
// confirmed persistence. No captured identity is copied into its document.
async function checkCollectionNavigation(root, navigation) {
  const {checkCollectionController} = await import('./check-origin-trace-collection.mjs');
  const deferred = () => {let resolve; const promise = new Promise(done => {resolve=done;}); return {promise,resolve};};
  const setup = async () => {
    const fixture = await checkCollectionController(root, true);
    const {state,elements,ui} = fixture;
    let screen='traffic', notice='', focus=0;
    const raf=[];
    state.requests=[{id:'native-1',origin:'live',operation:'request_started',tabId:'1',method:'POST',path:'https://fixture.invalid/path?secret=omitted#fragment',
      events:[{session_id:'11',process_id:17,sequence_number:'5',request_id:'7',type:'request_started'}]}];
    state.selectedRequestId='native-1';
    elements.requestCollectionPivot={textContent:'Add to Collection'};
    elements.collectionRequestName.focus=()=>{focus++;};
    const context=createContext({state,elements,URL,Number,sourceFactsPanel:{},requestAnimationFrame:fn=>raf.push(fn),renderInspector(){},
      refreshApiCollection:ui.refreshApiCollection,createCollectionRequest:ui.createCollectionRequest,
      document:{querySelector:()=>({id:`screen-${screen}`})},
      showScreen:name=>{screen=name;}});
    const app=await readResearchUiApp(root);
    const requestRoot=app.slice(app.indexOf('      function requestTraceRoot('),app.indexOf('      function requestSignalProfileSelection('));
    runInContext(`function integerText(event,field){return String(event[field]);}\n${requestRoot}\n`+navigation+`;investigationNotice=message=>{noticeWriter(message);};`,Object.assign(context,{noticeWriter:value=>{notice=value;}}));
    return {...fixture,context,run:code=>runInContext(code,context),screen:()=>screen,notice:()=>notice,focus:()=>focus,flush:()=>raf.splice(0).forEach(fn=>fn())};
  };
  const settle=async(t,code,mutate)=>{
    const pending=t.run(code);assert.equal(t.pending.length,1);
    mutate?.();t.pending.shift().resolve({ok:true,status:304,headers:{get:()=>null}});
    for(let i=0;i<10;i++)await Promise.resolve();return pending;
  };
  {
    const t=await setup();t.state.collectionDraftDirty=true;t.state.collectionRequestDraftId=1;t.state.collectionRequestDraftCreatedAt=1000;
    assert.equal(await settle(t,'copyInvestigationRequestToCollection()'),null);assert.equal(t.pending.length,0);
    assert.equal(t.state.collectionDraftDirty,true);assert.equal(t.screen(),'traffic');assert.match(t.notice(),/Unsaved edits|declined/);
  }
  for(const change of ['request','session','interaction']) {
    const t=await setup();assert.equal(await settle(t,'copyInvestigationRequestToCollection()',()=>{
      if(change==='request')t.state.selectedRequestId='other';else if(change==='session')t.state.requests[0].events=[{...t.state.requests[0].events[0],session_id:'12'}];else t.run('retireInvestigationReturn()');
    }),null);assert.equal(t.pending.length,0);assert.equal(t.screen(),'traffic');
  }
  for(const outcome of ['success','newer','refused']) {
    const t=await setup();const first=t.run('copyInvestigationRequestToCollection()');
    assert.equal(await t.run('copyInvestigationRequestToCollection()'),null,'Repeat copy must not start a second write');
    t.pending.shift().resolve({ok:true,status:304,headers:{get:()=>null}});for(let i=0;i<10;i++)await Promise.resolve();
    assert.equal(t.pending.length,1);const action=t.pending.shift();assert.equal(action.url,'/api/api-collection/actions');
    const submitted=JSON.parse(action.options.body);assert(!action.options.body.includes('secret'));
    const saved=structuredClone(t.state.apiCollection);saved.generation++;
    saved.requests=submitted.requests.map(value=>({...value,created_at_ms:value.created_at_ms??2000,updated_at_ms:2000}));
    if(outcome==='newer')t.run('retireInvestigationReturn()');
    action.resolve({ok:outcome!=='refused',status:outcome==='refused'?500:200,headers:{get:()=>null},json:async()=>outcome==='refused'?{error:'save refused'}:saved});
    const id=await first;t.flush();
    assert.equal(t.focus(),outcome==='success'?1:0,'Late copy cannot focus another workspace');
    assert.equal(t.screen(),outcome==='success'?'api-collection':'traffic');
    assert.equal(t.actions.length,0,'Copy never sends or evaluates a request');
    if(outcome==='refused')assert.equal(id,null);else {
      assert(Number.isSafeInteger(id));const recipe=t.state.apiCollection.requests.find(item=>item.id===id);
      assert.equal(recipe.url,'https://fixture.invalid/path');assert.equal(recipe.body,'');assert.equal(recipe.headers.length,0);assert.equal(recipe.variables.length,0);
    }
  }
  console.log('PASS exact request→Collection confirmed copy, query stripping, actual dirty guard, stale selection/session/interaction, repeated copy, failed save, late focus and no execution (not rendered QA)');
}
