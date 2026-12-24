// Original scripted native replies. These fixtures never execute page JavaScript.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {countTextSource} from './count-text-source.mjs';

export function createConsoleFixture() {
  const fixture = {session:null, sequence:10, target:'101', calls:[], messages:[], pending:[], endless:[], inspectMode:'ok', stateMode:'ok', pollMode:'ok', propertyCount:48, request:0, receipts:[], receiptSequence:0, errors:[]};
  const value = (type,text,handle) => ({type,text,...(handle?{handle}:{})});
  const state = () => ({contract_version:2,state:fixture.session?'ready':'idle',session_id:fixture.session,available:true});
  const targets = () => [{id:fixture.target,origin:'https://fixture.invalid',label:'Console workbench fixture',url:'https://fixture.invalid/console',main_frame:true}];
  fixture.respond = async (path, action) => {
    if (path === '/api/native-console') return fixture.stateMode === 'error' ? {status:503,body:{error:'Synthetic unavailable backend'}} : {status:200,body:state()};
    // This fixture's session never permits document-start scripts, so the panel
    // must stay usable with the experiment reported as unavailable.
    if (path.startsWith('/api/native-console/document-start')) return {status:200,body:{contract_version:4,available:true,state:fixture.session?'ready':'idle',session_id:fixture.session,
      document_start:{status:'unavailable',permitted:false,scripts:[],message:'Synthetic session does not permit document-start scripts'},
      limits:{record_bytes:4294967295,page_bytes:8388608,retained_bytes:67108864}}};
    fixture.calls.push(structuredClone(action));if(fixture.calls.length>512)throw new Error('Synthetic action limit exceeded');
    if (action.action === 'start') {fixture.session=String(++fixture.sequence);fixture.request=0;return {status:200,body:{...state(),targets:targets(),truncated:false}};}
    if (action.action === 'stop') {fixture.session=null;return {status:200,body:state()};}
    if (action.action === 'targets') {fixture.target=String(Number(fixture.target)+1);return {status:200,body:{...state(),targets:targets(),truncated:false}};}
    // Stop reaches the running command without its session lock.
    if (action.action === 'interrupt') {assert.equal(action.session_id,fixture.session);const stop=fixture.endless.shift();if(stop)stop();return {status:200,body:{contract_version:2,state:'ready',session_id:fixture.session,command:stop?'stopping':'none'}};}
    assert.equal(action.session_id,fixture.session);
    assert.equal(action.target_id,fixture.target);
    const command=action.command, requestId=String(++fixture.request);
    let runtime={status:'ok',text:'Complete'};
    if (command.operation === 'evaluate') {
      if (command.source === 'fixture.slow') await new Promise(resolve=>fixture.pending.push(resolve));
      if (command.source === 'fixture.endless') {await new Promise(resolve=>fixture.endless.push(resolve));return {status:200,body:{...state(),status:'stopped',type:'undefined',text:'Stopped; changes are not rolled back',code:'cancelled',details:{}}};}
      if (command.source === 'fixture.fail') return {status:503,body:{error:'Synthetic transport failure'}};
      if (command.source === 'fixture.stale') return {status:200,body:{...state(),status:'stale_target',text:'Synthetic document replaced',request_id:requestId}};
      runtime={status:'ok',value:command.source==='fixture.object'?value('object','Object {alpha, guarded, nested}', '1'):command.source==='fixture.malformed'?{type:'invented',text:'bad'}:command.source==='fixture.throw'?null:value('number','42')};
      if(command.source==='fixture.throw') runtime={status:'exception',text:'Synthetic exception: inert <script>text</script>'};
      // window and document describe themselves by their class, as the native runtime does; an older browser says Object.
      const described={'fixture.window':['Window','7'],'fixture.document':['HTMLDocument','13'],'fixture.map':['Map(2)','14'],'fixture.element':['<button#go>','8'],'fixture.array':['Array(2)','9'],'fixture.plain':['Object','12']}[command.source];
      if(described) runtime={status:'ok',value:value('object',...described)};
    }
    if (command.operation === 'listeners') runtime=command.handle==='12'?{status:'error',text:'Select an Element, document or window to inspect its listeners'}
      :{status:'ok',properties:[{name:'click',value:value('function','ƒ onTap(…)','11')}],more:false,offset:0};
    if (command.operation === 'inspect') {
      if(fixture.inspectMode==='pending') await new Promise(resolve=>fixture.pending.push(resolve));
      const end=Math.min(fixture.propertyCount,command.offset+16);
      const internal=(name,inner)=>({name,internal:true,value:inner});
      const of={'14':{properties:[internal('[[Prototype]]',value('object','Map','15')),internal('[[Entries]]',value('object','Array(2)','16'))],more:false,offset:0},
        '16':{properties:[{...internal('0',value('number','1')),key:value('string','a')},{...internal('1',{...value('string','x\ufffd'),lone_surrogates:1}),key:value('object','Object','17')}],more:false,offset:2},
        '17':{properties:[{name:'Symbol(k\ufffd)',name_lone_surrogates:1,symbol:true,value:value('number','3')},...Array.from({length:15},(_,i)=>({name:`p${i}`,value:value('number',String(i))})),
          internal('[[Prototype]]',value('object','Object','18')),internal('[[PrimitiveValue]]',value('number','4'))],more:true,offset:16}}[command.handle];
      if(of) return {status:200,body:{...state(),request_id:requestId,runtime:{status:'ok',...of}}};
      runtime=fixture.inspectMode==='error'?{status:'error',text:'Synthetic expired handle'}:{status:'ok',properties:Array.from({length:Math.max(0,end-command.offset)},(_,i)=>({name:`property${command.offset+i}`,value:i===1?value('accessor','[Getter]'):value('string',`inert <script>${command.offset+i}</script>`)})),offset:end,more:end<fixture.propertyCount};
    }
    if(command.operation==='poll'&&fixture.pollMode==='error')return {status:503,body:{error:'Synthetic poll failure'}};
    if(command.operation==='poll'){
      runtime={status:'ok',messages:fixture.messages.splice(0,32),dropped:0};
      if(fixture.pollMode==='pending')await new Promise(resolve=>fixture.pending.push(resolve));
    }
    if(command.operation==='complete') runtime={status:'ok',items:[]};
    return {status:200,body:{...state(),request_id:requestId,runtime}};
  };
  const respond=fixture.respond;
  fixture.respond=async(path,action)=>{
    const receipt={sequence:++fixture.receiptSequence,phase:'pending',action:action?.action||'state',session_id:action?.session_id||null,target_id:action?.target_id||null,operation:action?.command?.operation||null,source:action?.command?.source?.slice(0,128)||null,offset:action?.command?.offset??null};
    fixture.receipts.push(receipt);if(fixture.receipts.length>512)fixture.receipts.shift();
    try {
      const reply=await respond(path,action);
      Object.assign(receipt,{phase:'complete',session_id:action?.session_id||reply.body.session_id,request_id:reply.body.request_id||null,http_status:reply.status,status:reply.body.runtime?.status||reply.body.status||reply.body.state,value:reply.body.runtime?.value?.text?.slice(0,256)||null,property_offset:reply.body.runtime?.offset??null,message_count:reply.body.runtime?.messages?.length??null});
      return reply;
    } catch(error) {receipt.phase='failed';receipt.error=String(error.message).slice(0,2048);throw error;}
  };
  fixture.release=()=>{for(const resolve of fixture.pending.splice(0)) resolve();};
  fixture.handle=async (request,response)=>{
    try {
      const path=new URL(request.url,'http://127.0.0.1').pathname;
      if(!['/api/native-console','/api/native-console/document-start','/api/native-console/actions'].includes(path))return false;
      let text='';for await(const chunk of request){text+=chunk;if(text.length>65536)throw new Error('Synthetic request exceeds fixture bound');}
      const reply=await fixture.respond(path,text?JSON.parse(text):null);
      if(!response.destroyed){response.writeHead(reply.status,{'Content-Type':'application/json'});response.end(JSON.stringify(reply.body));}return true;
    } catch(error) {
      fixture.errors.push(String(error.stack||error).slice(0,8192));if(fixture.errors.length>8)fixture.errors.shift();
      if(!response.destroyed){response.writeHead(500,{'Content-Type':'application/json'});response.end(JSON.stringify({error:'Synthetic fixture failure; see fixture receipts'}));}
      return true;
    }
  };
  return fixture;
}

// Input coordinates must be measured after the shared pane refresh and the
// disclosure's asynchronous toggle/ResizeObserver positioning have painted.
// This observes rendering only; strict hit testing and real input stay in click.

// Deterministically model the browser's scroll clamping when the shared
// divider temporarily expands a scrollport during restore/measure/reapply.
async function checkConsolePaneScroll(root) {
  let total=620, mainSize=360, trackWrites=0, serial=0, visible=true;const mutations=[],extraOwners=[];
  // The workspace panels stand 6 px apart (control_system.css); the divider sits in that gap.
  const gap=6;
  const queue=new Map(), documentEvents={}, windowEvents={}, parents=new Map();
  const scrollOwner=(contentHeight,extent)=>{let top=0,left=0;return {isConnected:true,contentHeight,
    get scrollTop(){return top;},set scrollTop(value){top=Math.max(0,Math.min(value,this.contentHeight-extent()));},
    get scrollLeft(){return left;},set scrollLeft(value){left=Math.max(0,Math.min(value,400));}};};
  const reading=scrollOwner(340,()=>mainSize),innerReading=scrollOwner(200,()=>mainSize-160),consoleReading=scrollOwner(800,()=>total-mainSize);
  const plainStyle=()=>({setProperty(){},removeProperty(){}});
  const node=()=>({id:'',hidden:false,dataset:{},style:plainStyle(),parentElement:null,attributes:{},classList:{add(){},remove(){}},listeners:{},setAttribute(k,v){this.attributes[k]=v;},addEventListener(k,v){this.listeners[k]=v;},getClientRects(){return [];},getBoundingClientRect(){return {left:0,right:360,top:0,bottom:total,width:360,height:total};},querySelector(){return node();}});
  const body=node();body.children=[];body.append=n=>body.children.push(n);
  const workspace=node();workspace.parentElement=body;
  workspace.style={setProperty(name,value){if(name==='grid-template-rows'){trackWrites++;mainSize=Number.parseFloat(value);}},removeProperty(name){if(name==='grid-template-rows'){trackWrites++;mainSize=360;reading.scrollTop=Math.max(0,Math.min(reading.scrollTop,reading.contentHeight-mainSize));innerReading.scrollTop=Math.max(0,Math.min(innerReading.scrollTop,innerReading.contentHeight-(mainSize-160)));for(const owner of extraOwners)owner.scrollTop=0;}}};
  const main=node(),panel=node();main.id='main';panel.id='native-console-panel';
  main.getClientRects=panel.getClientRects=()=>visible?[{}]:[];main.parentElement=panel.parentElement=workspace;
  main.getBoundingClientRect=()=>({left:0,right:360,top:0,bottom:mainSize,width:360,height:mainSize});
  panel.getBoundingClientRect=()=>({left:0,right:360,top:mainSize+gap,bottom:total+gap,width:360,height:total-mainSize});
  workspace.querySelector=selector=>selector==='.main'?main:panel;
  parents.set('#workspace',workspace);parents.set('main',main);parents.set('#native-console-panel',panel);
  const document={body,querySelector:selector=>{if(!parents.has(selector))parents.set(selector,node());return parents.get(selector);},createElement:()=>node(),addEventListener:(name,fn)=>documentEvents[name]=fn};
  const enqueue=fn=>{queue.set(++serial,fn);return serial;},cancel=id=>queue.delete(id);
  const flush=()=>{let count=0;while(queue.size){assert(++count<20,'Pane scheduling must settle');const [id,fn]=queue.entries().next().value;queue.delete(id);fn();}};
  const context={document,window:{addEventListener:(name,fn)=>windowEvents[name]=fn},innerWidth:360,innerHeight:740,
    localStorage:{getItem:()=>JSON.stringify({'native-console':.42}),setItem(){}},isPlainObject:value=>!!value&&typeof value==='object',
    requestAnimationFrame:enqueue,cancelAnimationFrame:cancel,setTimeout:enqueue,clearTimeout:cancel,
    MutationObserver:class{constructor(fn){mutations.push(fn);}observe(){}},ResizeObserver:class{observe(){}},
    getComputedStyle:element=>({display:element===workspace?'grid':'block',rowGap:element===workspace?`${gap}px`:'normal',overflowX:'visible',overflowY:'visible',getPropertyValue:name=>name==='--pane-divider-reach'?'4px':`${mainSize}px ${total-mainSize}px`})};
  runInNewContext(await readFile(join(root,'apps/research-ui/pane_layout.js'),'utf8')+';initializePaneLayout();',context);flush();
  assert(mainSize<reading.contentHeight,'Saved dock must create the short scrollable upper pane');
  const initialWrites=trackWrites;reading.scrollTop=60;innerReading.scrollTop=40;consoleReading.scrollTop=50;
  for(const owner of [reading,innerReading,consoleReading]){documentEvents.scroll({target:owner});flush();
    assert.equal(reading.scrollTop,60,'A pure scroll must not expand the pane and clamp its reading position');
    assert.equal(innerReading.scrollTop,40,'A nested list scroll must keep its own reading position');
    assert.equal(consoleReading.scrollTop,50,'Console scrolling must keep the upper pane independent');
    assert.equal(trackWrites,initialWrites,'A pure scroll must reposition dividers without rewriting layout tracks');
  }
  // The ordinary broker refresh mutates observed hidden attributes even while
  // the same pane remains on screen. Its full measurement must be transactional.
  for(let i=0;i<3;i++){mutations[0]([{attributeName:'hidden'}]);flush();
    assert.equal(reading.scrollTop,60,'A full mutation refresh must preserve the outer reading offset');
    assert.equal(innerReading.scrollTop,40,'A full mutation refresh must preserve nested reading offsets');
    assert.equal(consoleReading.scrollTop,50,'A full mutation refresh must preserve Console reading offset');
  }
  reading.scrollTop=17;innerReading.scrollLeft=90;mutations[0]([{attributeName:'hidden'}]);flush();
  assert.equal(reading.scrollTop,17,'Current selection-driven offsets win over the last scroll-event value');assert.equal(innerReading.scrollLeft,90,'Horizontal reading offset is retained');
  reading.scrollTop=60;reading.contentHeight=308;total=700;windowEvents.resize({type:'resize'});flush();
  assert.equal(reading.scrollTop,14,'A real resize must clamp to the final extent, not the temporary default extent');
  reading.contentHeight=300;reading.scrollTop=0;mutations[0]([{attributeName:'hidden'}]);flush();assert.equal(reading.scrollTop,0,'An explicit move to the top must not resurrect a prior offset');
  innerReading.isConnected=false;mutations[0]([{attributeName:'hidden'}]);flush();innerReading.isConnected=true;innerReading.scrollTop=20;
  mutations[0]([{attributeName:'hidden'}]);flush();assert.equal(innerReading.scrollTop,0,'Detached owners are pruned rather than retained across reinsertion');
  total=700;windowEvents.resize({type:'resize'});documentEvents.scroll({target:reading});flush();assert(trackWrites>initialWrites,'A coalesced resize still requires full layout');
  const resizedWrites=trackWrites;documentEvents.scroll({target:reading});windowEvents.resize({type:'resize'});flush();assert(trackWrites>resizedWrites,'A resize after scroll must upgrade the pending refresh');
  const handle=body.children.find(child=>child.id==='pane-divider-native-console'),beforeKey=mainSize;
  handle.listeners.keydown({key:'ArrowDown',preventDefault(){},stopPropagation(){}});assert.equal(mainSize,beforeKey+10,'Divider keyboard resize must remain active');assert.equal(handle.style.top,`${mainSize+gap/2-4}px`,'Divider hit target follows its split, centered in the panel gap');assert.equal(handle.dataset.gap,'','A divider across a gap is marked for its resting style');
  visible=false;mutations[0]([{attributeName:'hidden'}]);flush();assert.equal(handle.hidden,true,'Visibility changes must retire the divider');visible=true;mutations[0]([{attributeName:'hidden'}]);flush();assert.equal(handle.hidden,false,'Reopening must restore full layout measurement');
  // A focused divider that retires because its range is gone (the window shrank
  // below it, #603) must not drop focus to the body, which restarts Tab at the top
  // of the document. Focus goes to the first visible control of the pane it resized.
  const panelControl={focused:0,getClientRects:()=>[{}],focus(options){this.focused++;this.options=options;document.activeElement=this;}};
  panel.querySelectorAll=()=>[panelControl];main.querySelectorAll=()=>[];
  document.activeElement=handle;total=400;windowEvents.resize({type:'resize'});flush();
  assert.equal(handle.hidden,true,'A split without room has no divider');
  assert.equal(document.activeElement,panelControl,'A focused divider that retires hands focus to its pane\'s first visible control');
  assert.equal(panelControl.options.preventScroll,true,'The hand-over must not scroll the pane');
  total=700;windowEvents.resize({type:'resize'});flush();assert.equal(handle.hidden,false,'The divider returns with room');
  document.activeElement=null;total=400;windowEvents.resize({type:'resize'});flush();
  assert.equal(panelControl.focused,1,'A divider that is not focused moves no focus when it retires');
  total=700;windowEvents.resize({type:'resize'});flush();assert.equal(handle.hidden,false,'The divider returns again');
  // Counterexample for the old reopen -> immediate summary click sequence:
  // the strict pre-input hit test can pass, then the scheduled real pane refresh
  // moves the summary before pointer delivery. No toggle-positioning or scroll
  // callback is required for that miss. Outside dismissal is checked separately
  // in the controller fixture. This models a possible ordering; the old CI
  // screenshot does not establish its input coordinates or disclosure state.
  const closeDock=()=>{visible=false;mutations[0]([{attributeName:'hidden'}]);flush();};
  const reopenDock=()=>{visible=true;mutations[0]([{attributeName:'hidden'}]);};
  const summaryBox=()=>({top:panel.getBoundingClientRect().top+4,bottom:panel.getBoundingClientRect().top+30});
  const pointerClick=()=>{
    const before=summaryBox(),y=(before.top+before.bottom)/2;
    assert(y>=before.top&&y<=before.bottom,'The baseline pre-input hit test passes');
    flush();const after=summaryBox();
    assert(y>=after.top&&y<=after.bottom,'Pane refresh moved the summary before pointer delivery');
  };
  closeDock();reopenDock();
  assert.throws(pointerClick,/Pane refresh moved the summary/,'The original immediate click must expose the scheduling counterexample');
  closeDock();reopenDock();
  {
    const queued=queue.size,result=runInNewContext('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))',context);
    assert(result&&typeof result.then==='function'&&queue.size>queued,'Readiness must observe a future render frame');
    flush();await result;
  }
  assert.doesNotThrow(pointerClick,'Read-only paint readiness must precede strict measurement and pointer delivery');
  console.log('PASS Console immediate-reopen pointer counterexample and read-only paint readiness (production pane scheduler; not rendered QA)');
  for(let i=0;i<65;i++){const owner=scrollOwner(800,()=>100);owner.scrollTop=10;extraOwners.push(owner);documentEvents.scroll({target:owner});}flush();mutations[0]([{attributeName:'hidden'}]);flush();
  assert.equal(extraOwners[0].scrollTop,0,'The oldest of 65 registered owners must be dropped');assert(extraOwners.slice(1).every(owner=>owner.scrollTop===10),'The 64 most recent owners remain preserved');
  extraOwners[1].scrollTop=0;documentEvents.scroll({target:extraOwners[1]});flush();extraOwners[1].scrollTop=10;mutations[0]([{attributeName:'hidden'}]);flush();assert.equal(extraOwners[1].scrollTop,0,'Returning to the origin removes an owner from tracking');
  console.log('PASS Console pane-scroll and mutation-refresh clamp regressions, nested/current offsets, final resize clamping, bounded/dropped/detached owners, resize/visibility scheduling and divider keyboard geometry (geometry model; not rendered QA)');
}

export async function checkConsoleCompletion(root) {
  const syntax = (await Promise.all(['source_syntax.js', 'source_syntax_mapping.js', 'source_syntax_pretty.js', 'source_syntax_tokens.js', 'source_syntax_highlight.js']
    .map(name => readFile(join(root, 'apps/research-ui', name), 'utf8')))).join('\n');
  const completion = await readFile(join(root, 'apps/research-ui/native_console_completion.js'), 'utf8');
  const {suggest, query, lex, tokens} = runInNewContext(syntax + completion +
    ';({suggest:nativeConsoleSuggestions,query:nativeConsoleCompletionQuery,lex:nativeConsoleLex,tokens:sourcePrettyTokens})');
  const plain = value => JSON.parse(JSON.stringify(value));
  for (const [source, caret, prefix, start, end, path, names] of [
    ['document.que', 12, 'que', 9, 12, ['document'], ['querySelector', 'querySelectorAll']],
    ['document?.que', 13, 'que', 10, 13, ['document'], ['querySelector', 'querySelectorAll']],
    ['document.  que', 14, 'que', 11, 14, ['document'], ['querySelector', 'querySelectorAll']],
    ['/* inert */ Math.ra', 19, 'ra', 17, 19, ['Math'], ['random']],
    ['// inert\nMath.ra', 16, 'ra', 14, 16, ['Math'], ['random']],
    ['"😀"; document.querySelectorAll', 20, 'query', 15, 31, ['document'], ['querySelector']],
  ]) {
    const expected = {prefix, start, end, source, caret};
    const local = suggest(source, caret);
    assert.deepEqual(plain({...local, items:undefined}), expected, source);
    assert.deepEqual(Array.from(local.items, item => item.name), names, source);
    assert.deepEqual(plain(query(source, caret)), {path, ...expected}, source);
  }
  for (const source of ['"document.que', "'document.que", '`document.que',
    '// document.que', '/* document.que', '/document.que',
    'const pattern = /document.que', 'document.que' + '\u0001' + '// unfinished']) {
    for (const explicit of [false, true]) {
      assert.equal(suggest(source, source.length, explicit), null, source);
      assert.equal(query(source, source.length, explicit), null, source);
    }
  }
  // Catalog-only inference may inspect syntax for a known return type. Native
  // queries must still reject calls, computed keys, and literal receivers.
  for (const source of ['document.querySelector("a").sty', 'new Map().ge',
    '[1, 2].ma', '"snow".toU', 'Promise.resolve(1).th']) {
    assert(suggest(source, source.length), source);
    assert.equal(query(source, source.length), null, source);
  }
  for (const source of ['window[pageGetter()].', 'customPageObject.']) {
    assert.equal(suggest(source, source.length), null, source);
  }
  assert.equal(query('window[pageGetter()].', 'window[pageGetter()].'.length), null);
  assert.deepEqual(Array.from(query('customPageObject.', 17).path), ['customPageObject']);
  assert.equal(suggest('Math.log', 8), null, 'An exact name must remain ready to run');
  assert.equal(suggest('Math.log', 8, true).items[0].name, 'log');
  for (const complete of [suggest, query]) {
    assert.equal(complete('', 0), null);
    assert(complete('', 0, true));
    assert.equal(complete('document.', -1), null);
    assert.equal(complete('document.', 10), null);
    // No source, path or identifier is too long to complete.
    assert(complete(' '.repeat(1 << 20) + 'document.que', (1 << 20) + 12));
    assert(complete('document.que' + ' '.repeat(1 << 20), 12));
  }
  const chain = Array(32).fill('owner').join('.') + '.pr';
  assert.equal(query(chain, chain.length).path.length, 32);
  for (const source of ['a'.repeat(4096) + '.', 'a'.repeat(4096)]) assert(query(source, source.length), 'long identifiers are accepted');
  // Completion lexes incrementally. Whatever the edit, the tokens equal a
  // fresh lex of the same text, and the tokens that ended before the edited
  // line are the previous pass's own, so a keystroke never re-lexes them.
  const plainTokens = list => list.map(({kind, start, end, text}) => ({kind, start, end, text}));
  const significant = list => list.filter(token => !['whitespace', 'comment', 'line-comment'].includes(token.kind));
  const base = 'const a = "x\\"y";\n/* block\n comment */ let r = /re[/]g/i;\nconst t = `tick\n${a}`;\n' +
    'x = a / b / c; // line\nfoo.bar?.baz(1.5e3, .5, 0x1f);\n';
  let text = base.repeat(64);
  const edits = [[40, 0, '"'], [41, 1, ''], [text.length - 3, 0, '\u0060'], [200, 0, '/*'], [205, 0, '*/'], [12, 0, '\n'],
    [text.length, 0, 'document.que'], [300, 6, ''], [500, 0, '/ x /'], [0, 0, '`'], [0, 1, ''], [777, 0, "'"]];
  lex(text);
  for (const [at, removed, inserted] of edits) {
    const position = Math.min(at, text.length), before = lex(text).tokens.slice();
    text = text.slice(0, position) + inserted + text.slice(position + removed);
    const lexed = lex(text);
    assert.deepEqual(plainTokens(lexed.tokens), plainTokens(tokens(text, 'javascript')), `edit at ${position}`);
    assert.deepEqual(plainTokens(lexed.significant), plainTokens(significant(tokens(text, 'javascript'))), `significant after edit at ${position}`);
    const line = text.lastIndexOf('\n', position - 1) + 1;
    const kept = before.filter(token => token.end < line);
    assert(kept.every((token, index) => lexed.tokens[index] === token), `tokens before the edited line are reused at ${position}`);
  }
  console.log('PASS Console completion shared lexical boundaries, UTF-16 ranges, catalog/native separation, unlimited input/path/identifier length and incremental lexing (not rendered QA)');
}

// Behavioral DOM fixture only. Pixel, hit testing and keyboard coverage use the
// same browser driver as Requests, through --console-ui-browser.
// The open Console keeps the Traffic list in one order: every fixed row above
// the table has its own track, so none takes the table's flexible one, and a
// list too short for them turns compact as it does above an open request.
export async function checkTrafficBesideConsole(root) {
  const read=name=>readFile(join(root,'apps/research-ui',name),'utf8');
  const [html,view,...sheets]=await Promise.all(['index.html','traffic_view.js','traffic_ledger.css','console_workbench.css'].map(read));
  const pane=html.slice(html.indexOf('<div class="request-pane">'),html.indexOf('<div class="request-table"'));
  const fixedRows=[...pane.matchAll(/^ {16}<div /gmu)].length;
  assert.equal(fixedRows,4,'filters, notice, scope and time overview stand above the table');
  for(const [index,sheet] of sheets.entries()){
    const tracks=[...sheet.matchAll(/\.request-pane \{[^}]*grid-template-rows: repeat\((\d+), max-content\) minmax\(112px, 1fr\)/gu)].map(match=>Number(match[1]));
    assert(tracks.length>0);assert.deepEqual(tracks,tracks.map(()=>fixedRows),`${['traffic_ledger','console_workbench'][index]}.css gives each fixed row a track`);
  }
  const start=view.indexOf('const TRAFFIC_SHORT_LIST_HEIGHT'),end=view.indexOf('// Reuse the explicit export-copy policy',start);assert(start>=0&&end>start);
  const {watchTrafficSplit}=runInNewContext(view.slice(start,end)+';({watchTrafficSplit})',{ResizeObserver:class{observe(){}},MutationObserver:class{observe(){}}});
  const shortAt=(height,detailTop=null)=>{
    const box=(top,bottom,width=700)=>({getBoundingClientRect:()=>({top,bottom,height:bottom-top,width}),dataset:{},clientWidth:width});
    const tabs={dataset:{}},domain=box(0,28,200),list={...box(0,detailTop||height),querySelector:selector=>selector==='.request-tab-row'?tabs:domain};
    const detail={...box(detailTop??0,height),hidden:detailTop===null};
    const grid={...box(0,height),style:{setProperty(){}},querySelector:selector=>selector==='.request-pane'?list:detail};
    watchTrafficSplit(grid);assert.equal(grid.dataset.detailStacked,String(detailTop>0),'only a request below the list is stacked');return grid.dataset.shortSplit;
  };
  assert.equal(shortAt(244),'true','the least the Console leaves, 760x560');assert.equal(shortAt(346),'false','1180x679 beside the default Console');
  assert.equal(shortAt(799,400),'true','stacked above an open request');assert.equal(shortAt(800,400),'false');
  assert.equal(shortAt(345,0),'true','narrowed by an open request beside it, 1180x679 with the default Console');assert.equal(shortAt(400,0),'false');
  console.log('PASS Traffic list beside the open Console: one grid track per fixed row, compact when too short (stylesheets and production watcher; not rendered QA)');
}

export async function checkConsoleDOM(root) {
  await checkConsoleCompletion(root);
  await checkConsolePaneScroll(root);
  let document;
  class Node {
    constructor(tag='div') {this.tagName=tag;this.children=[];this.parentNode=null;this.dataset={};this.style={};this.attributes={};this.listeners={};this._text='';this.className='';this.value='';this.hidden=false;this.disabled=false;this.scrollTop=0;this.clientHeight=100;this.clientWidth=600;this.scrollHeight=100;this.selectionStart=0;this.selectionEnd=0;}
    get isConnected(){return this===document.body||!!this.parentNode?.isConnected;}
    get firstElementChild(){return this.children[0];}
    get childNodes(){return this.children;}
    get nodeType(){return this.tagName==='text'?3:1;}
    get data(){return this.textContent;}
    get textContent(){return this._text+this.children.map(child=>child.textContent).join('');}
    set textContent(text){this.replaceChildren();this._text=String(text);}
    get options(){return this.children;}
    get selectedOptions(){return this.children.filter(child=>child.value===this.value);}
    append(...children){for(let child of children){if(typeof child==='string'){const text=new Node('text');text.textContent=child;child=text;}if(child.tagName==='fragment'){this.append(...[...child.children]);continue;}child.remove();child.parentNode=this;this.children.push(child);}}
    prepend(...children){const tail=this.children;this.children=[];this.append(...children);for(const child of tail)this.children.push(child);}
    replaceChildren(...children){for(const child of this.children)child.parentNode=null;this.children=[];this._text='';this.append(...children);if(this.tagName==='select'&&!this.children.some(child=>child.value===this.value))this.value=this.children[0]?.value||'';}
    remove(){if(this.parentNode){this.parentNode.children.splice(this.parentNode.children.indexOf(this),1);this.parentNode=null;}}
    setAttribute(name,value){this.attributes[name]=String(value);}
    getAttribute(name){return this.attributes[name]??null;}
    removeAttribute(name){delete this.attributes[name];}
    matches(selector){return selector==='*'&&this.tagName!=='text'||selector[0]==='.'?selector==='*'||this.className.split(' ').includes(selector.slice(1)):selector[0]==='#'?this.id===selector.slice(1):this.tagName===selector;}
    querySelectorAll(selector){return this.children.flatMap(child=>[...(child.matches(selector)?[child]:[]),...child.querySelectorAll(selector)]);}
    querySelector(selector){return this.querySelectorAll(selector)[0]??null;}
    closest(selector){return this.matches(selector)?this:this.parentNode?.closest(selector)??null;}
    contains(node){return node===this||this.children.some(child=>child.contains(node));}
    addEventListener(name,callback){(this.listeners[name]??=[]).push(callback);}
    async emit(name,fields={}){for(const callback of this.listeners[name]??[])await callback({target:this,currentTarget:this,preventDefault(){},stopPropagation(){},...fields});}
    click(){return this.disabled?Promise.resolve():this.emit('click');}
    focus(){document.activeElement=this;}
    select(){} reportValidity(){return true;} setSelectionRange(start,end){this.selectionStart=start;this.selectionEnd=end;}
    getBoundingClientRect(){return {top:0,bottom:100,left:0,right:600,width:600,height:100};}
  }
  const body=new Node('body'),documentEvents={};
  document={body,activeElement:null,querySelector:selector=>body.querySelector(selector),createElement:tag=>new Node(tag),createTextNode:text=>{const node=new Node('text');node.textContent=text;return node;},createDocumentFragment:()=>new Node('fragment'),addEventListener:(name,fn)=>documentEvents[name]=fn,dispatchEvent(){}};
  const html=await readFile(join(root,'apps/research-ui/index.html'),'utf8');
  const ids=[...html.matchAll(/<(\w+)[^>]*\bid="(native-console-[\w-]+)"[^>]*>/g)];
  const panel=new Node('section');panel.id='native-console-panel';body.append(panel);
  for(const [,tag,id]of ids){if(id===panel.id)continue;const node=new Node(tag);node.id=id;panel.append(node);}
  const get=id=>document.querySelector('#native-console-'+id);
  const workspace=new Node();workspace.id='workspace';body.append(workspace);
  const summary=new Node('summary'),menu=new Node();menu.className='native-console-connection-body';get('connection').append(summary,menu);menu.append(get('start'),get('stop'),get('refresh'));get('target').append(new Node('option'));
  get('level').value='all';get('scroll').append(get('output'));get('output').clientHeight=100;get('scroll').clientHeight=1e9;get('source').value='';
  const fixture=createConsoleFixture();let copies=0;
  // The Console's parts load before it, as index.html loads them.
  const [transcriptPart,resultsPart,documentStartPart,source]=await Promise.all(['native_console_transcript.js','native_console_results.js','native_console_document_start.js','native_console.js']
    .map(name=>readFile(join(root,'apps/research-ui',name),'utf8')));
  const parts=`${countTextSource}\n${transcriptPart}\n${resultsPart}\n${documentStartPart}\n`;
  // Animation frames run only when a check advances them, 16 ms apart.
  const animation=[];let clock=0;
  const frames=(count=1)=>{for(let frame=0;frame<count;frame+=1){clock+=16;for(const callback of animation.splice(0))callback(clock);}};
  const context={document,TextEncoder,console,setTimeout,clearTimeout,setInterval(){},requestAnimationFrame:callback=>animation.push(callback),ResizeObserver:class{observe(){}},MutationObserver:class{observe(){}},CustomEvent:class{},navigator:{clipboard:{writeText:async()=>{copies++;}}},createNativeConsoleCompletion:()=>({close(){},keydown(){return false;}}),codeViewColor:(node,text)=>{node.append(document.createTextNode(text));return node;},sourcePrettyTokens:()=>[],fetch:async(path,options)=>{const reply=await fixture.respond(path,options?.body?JSON.parse(options.body):null);return {ok:reply.status===200,status:reply.status,json:async()=>reply.body};}};
  // The layout extent becomes settable so a model transcript can pass it.
  const staged=transcriptPart.replace('const transcriptExtent = 1 << 24;','let transcriptExtent = 1 << 24; ctx.extent = value => { transcriptExtent = value; };');assert.notEqual(staged,transcriptPart,'the transcript extent is declared where the fixture expects it');
  runInNewContext(`${countTextSource}\n${staged}\n${resultsPart}\n${documentStartPart}\n`+source.replace(/\}\)\(\);\s*$/, 'globalThis.testConsole = {initialize, logs, poll, renderControls, extent:value=>{ctx.extent(value);}, state:()=>({session,pending,submitting,generation,outputGeneration,entries:transcript.size()})};})();'),context);
  // Exercise production disclosure listeners separately from the scheduling
  // counterexample: positioning and inside pointers must never close the menu.
  get('connection').open=true;await get('connection').emit('toggle');
  assert.equal(get('connection').open,true);assert.equal(menu.style.width,'350px');
  for(const target of [summary,get('stop')]){documentEvents.pointerdown({target});assert.equal(get('connection').open,true);}
  documentEvents.pointerdown({target:body});assert.equal(get('connection').open,false);
  const api=context.testConsole;fixture.stateMode='error';await api.initialize();assert.match(get('notice').textContent,/Check availability/);assert.equal(get('start').disabled,true);fixture.stateMode='ok';await get('check').click();get('url').value='https://fixture.invalid/console';await get('start').click();
  // Event listener returns void for start; drain the serialized request.
  const settle=async()=>{for(let i=0;i<12;i++)await Promise.resolve();};await settle();
  get('target').value=fixture.target;await get('target').emit('change');await settle();
  const submit=async text=>{get('source').value=text;await get('source').emit('input');return get('form').emit('submit');};
  await submit('fixture.object');assert.equal(copies,0);assert.equal(fixture.calls.filter(call=>call.command?.operation==='inspect').length,0);
  const object=get('output').querySelector('.native-console-object');object.open=true;await object.emit('toggle');await settle();
  assert.equal(object.querySelectorAll('.native-console-property').length,16);assert.match(object.textContent,/\[Getter\]/);assert.equal(copies,0);
  const pager=object.querySelector('.native-console-property-pager');fixture.inspectMode='pending';pager.children[1].focus();const heldInspection=pager.children[1].click();await settle();assert.equal(pager.children[1].getAttribute('aria-disabled'),'true');assert.equal(document.activeElement,pager.children[1]);get('source').focus();fixture.inspectMode='ok';fixture.release();await heldInspection;await settle();assert.equal(document.activeElement,get('source'));
  assert.equal(object.querySelectorAll('.native-console-property').length,16);assert.match(object.textContent,/property16/);
  fixture.inspectMode='error';await pager.children[1].click();await settle();assert.match(object.textContent,/Previous page preserved/);assert.match(object.textContent,/property16/);
  fixture.inspectMode='ok';await pager.children[2].click();await settle();assert.match(object.textContent,/property32/);assert.equal(object.querySelectorAll('.native-console-property').length,16);
  // Live shrink is a valid empty terminal page, not malformed transport.
  await pager.children[0].click();await settle();assert.match(object.textContent,/property16/);
  fixture.propertyCount=4;pager.children[1].focus();await pager.children[1].click();await settle();
  assert.match(object.textContent,/4 properties remain/);assert.equal(pager.children[0].disabled,false);assert.equal(pager.children[0].textContent,'First properties');assert.equal(document.activeElement,pager.children[0]);assert.equal(object.querySelectorAll('.native-console-property').length,0);
  await pager.children[0].click();await settle();assert.equal(object.querySelectorAll('.native-console-property').length,4);assert.match(object.textContent,/property0/);
  // Repeated empty-page reload and later regrowth remain explicit and bounded.
  fixture.propertyCount=48;const response=fixture.respond;await submit('fixture.object');
  const growing=get('output').querySelectorAll('.native-console-object').at(-1);growing.open=true;await growing.emit('toggle');await settle();
  const growthPager=growing.querySelector('.native-console-property-pager');await growthPager.children[1].click();await settle();fixture.propertyCount=0;growthPager.children[1].focus();await growthPager.children[1].click();await settle();
  assert.match(growing.textContent,/0 properties remain/);assert.equal(document.activeElement,growthPager.children[0]);
  await growthPager.children[2].click();await settle();assert.match(growing.textContent,/0 properties remain/);
  fixture.propertyCount=48;growthPager.children[2].focus();await growthPager.children[2].click();await settle();assert.match(growing.textContent,/property32/);assert.equal(growing.querySelectorAll('.native-console-property').length,16);assert.equal(document.activeElement,growthPager.children[0]);
  // A populated lower offset or non-progressing more=true remains malformed.
  for(const malformed of [{properties:[],offset:-1,more:false},{properties:[{name:'bad',value:{type:'number',text:'1'}}],offset:4,more:false},{properties:[],offset:16,more:true},{properties:[],offset:1e6,more:false}]){
    fixture.respond=async(path,action)=>{const reply=await response(path,action);if(action?.command?.operation==='inspect')reply.body.runtime={status:'ok',...malformed};return reply;};
    await growthPager.children[0].click();await settle();assert.match(growing.textContent,/Malformed property page/);assert.match(growing.textContent,/property32/);assert.equal(growthPager.children[0].disabled,false);
  }
  fixture.respond=response;
  const pending=submit('fixture.slow');await settle();assert.equal(get('source').disabled,false);get('source').value='next draft';await get('source').emit('input');await get('form').emit('submit');assert.equal(fixture.calls.filter(call=>call.command?.source==='next draft').length,0);
  fixture.release();await pending;assert.equal(get('source').value,'next draft');assert.equal(api.state().submitting,false);
  // A command runs until it returns. Stop takes Run's place while it runs and
  // bypasses the queue the command holds; the command then reads Stopped.
  assert.equal(get('run').hidden,false);assert.equal(get('interrupt').hidden,true);
  const endless=submit('fixture.endless');await settle();
  assert.equal(get('run').hidden,true);assert.equal(get('interrupt').hidden,false);assert.equal(get('interrupt').textContent,'Stop');assert.match(get('composer-status').textContent,/Stop ends it/);
  await get('interrupt').click();await endless;await settle();
  assert.equal(fixture.calls.filter(call=>call.action==='interrupt').length,1);
  assert.equal(get('run').hidden,false);assert.equal(get('interrupt').hidden,true);assert.equal(get('interrupt').disabled,false);
  assert.match(get('output').textContent,/· Stopped/);assert.match(get('output').textContent,/changes are not rolled back/);
  // Input of any size: the transcript shows a command whole, and one past the
  // old 64 MiB bound is sent whole too.
  const long='/*'+'x'.repeat(10000)+'*/ fixture.long';await submit(long);await settle();
  const longRow=get('output').querySelectorAll('.native-console-command').at(-1);
  assert(longRow.textContent.includes(long),'A long command is shown whole');
  const texts=node=>node.tagName==='text'?[node.textContent]:node.children.flatMap(texts);
  assert(longRow.querySelector('.native-console-word')&&texts(longRow.querySelector('pre')).every(text=>text.length<=4096),'A long word in a command is drawn in bounded runs');
  assert.equal(fixture.calls.filter(call=>call.command?.source===long).length,1,'A long command is sent whole');
  const huge='x'.repeat(64*1024*1024+1);await submit(huge);await settle();
  assert.equal(fixture.calls.filter(call=>call.command?.source===huge).length,1,'A command past 64 MiB is sent whole');
  get('source').value='';await get('source').emit('input');
  // A refusal says its own words and leaves the connection, its document and
  // its poll alone while the back end still holds the session.
  await submit('fixture.fail');const refusedRow=get('output').querySelectorAll('.native-console-result').at(-1);assert.equal(refusedRow.dataset.status,'refused');assert.equal(refusedRow.querySelector('.native-console-value').textContent,'Synthetic transport failure.');
  assert.doesNotMatch(get('output').textContent,/Outcome unavailable/);assert.equal(get('badge').textContent,'Connected');assert.equal(get('target').value,fixture.target);assert.equal(get('source').disabled,false);
  fixture.pollMode='error';await api.poll();assert.equal(get('badge').textContent,'Connected');assert.equal(get('source').disabled,false);fixture.pollMode='ok';
  // One that nothing explains, since the state cannot be read either, is lost.
  fixture.stateMode='error';await submit('fixture.fail');fixture.stateMode='ok';assert.match(get('output').textContent,/Outcome unavailable/);assert.match(get('notice').textContent,/never retried/);assert.equal(get('source').disabled,true);
  const retained=get('output').textContent;await get('refresh').click();await settle();assert.equal(get('output').textContent.startsWith(retained),true);get('target').value=fixture.target;await get('target').emit('change');await settle();
  // An old object cannot silently bind to the replacement document.
  const calls=fixture.calls.length;await growthPager.children[0].click();await settle();assert.equal(fixture.calls.slice(calls).filter(call=>call.command?.operation==='inspect').length,0);assert.match(growing.textContent,/earlier document selection/);
  await submit('fixture.stale');assert.equal(get('target').value,'');assert.equal(get('source').disabled,true);
  await get('refresh').click();await settle();get('target').value=fixture.target;await get('target').emit('change');await settle();
  fixture.pollMode='error';fixture.stateMode='error';await api.poll();assert.equal(get('source').disabled,true);assert.equal(get('badge').textContent,'Connection lost');fixture.pollMode='ok';fixture.stateMode='ok';await get('refresh').click();await settle();get('target').value=fixture.target;await get('target').emit('change');await settle();
  // A quiet poll owns its old transcript epoch. Clear does not cancel the
  // native context or discard a command explicitly submitted after it.
  const contextGeneration=api.state().generation;
  fixture.messages.push({level:'info',text:'before-clear poll message',time:0});fixture.pollMode='pending';const oldPoll=api.poll();await settle();assert(fixture.pending.length);assert.equal(get('clear').disabled,false);
  const clear=get('clear').click();assert.equal(get('output').children.length,0);assert.equal(api.state().generation,contextGeneration);
  const afterClear=submit('fixture.afterClear');await settle();fixture.pollMode='ok';fixture.release();await oldPoll;await clear;await afterClear;await settle();
  assert.doesNotMatch(get('output').textContent,/before-clear poll message/);assert.match(get('output').textContent,/fixture.afterClear/);assert.match(get('output').textContent,/42/);assert.equal(document.activeElement,get('source'));
  const currentCommand=get('output').querySelector('.native-console-command');const currentResult=get('output').querySelectorAll('.native-console-result').at(-1);
  for(const row of [currentCommand,currentResult]){assert.equal(row.dataset.consoleSession,fixture.session);assert.equal(row.dataset.consoleDocument,fixture.target);assert.equal(row.dataset.commandNumber,currentCommand.dataset.commandNumber);assert.equal(row.dataset.requestId,currentCommand.dataset.requestId);}
  assert.equal(fixture.calls.filter(call=>call.command?.source==='fixture.afterClear').length,1);
  // A malformed quiet poll is owned and fails closed without partial output.
  const retainedBeforeMalformed=get('output').textContent;fixture.messages.push({level:'info',text:'must not partially append',time:0},{level:'invented',text:'bad',time:0});await api.poll();assert.equal(get('output').textContent,retainedBeforeMalformed);assert.equal(get('source').disabled,true);assert.match(get('notice').textContent,/Malformed page message/);
  await get('refresh').click();await settle();get('target').value=fixture.target;await get('target').emit('change');await settle();
  // Native Message emits finite numeric Unix milliseconds. Validate the
  // entire batch before any Date conversion, dropped marker or row insertion.
  for(const time of [-8640000000000000,-0.5,0,0.5,1700000000000.125,8640000000000000]){
    api.logs({messages:[{level:'info',text:'valid timestamp boundary',time}],dropped:0});await settle();
    assert.equal(get('output').children.at(-1).querySelector('.native-console-time').textContent,new Date(time).toLocaleTimeString());
  }
  let timestampCoercions=0;const coercibleTime={valueOf(){timestampCoercions++;return 0;},toString(){timestampCoercions++;return '0';}};
  const invalidTimes=[undefined,null,false,'0','2026-10-07T00:00:00Z',[],{}, {valueOf:0,toString:0},coercibleTime,NaN,Infinity,-Infinity,-8640000000000001,8640000000000001];
  const retainedBeforeTime=get('output').textContent,countsBeforeTime=get('output-count').textContent,entriesBeforeTime=api.state().entries;
  for(const time of invalidTimes){
    assert.throws(()=>api.logs({messages:[{level:'info',text:'must remain atomic',time:0},{level:'info',text:'invalid timestamp',time}],dropped:1}),/Malformed page message/);
    assert.equal(get('output').textContent,retainedBeforeTime);assert.equal(get('output-count').textContent,countsBeforeTime);assert.equal(api.state().entries,entriesBeforeTime);
  }
  assert.equal(timestampCoercions,0,'Timestamp validation must not coerce objects');
  fixture.messages.push({level:'info',text:'must remain atomic',time:0},{level:'info',text:'bad time',time:{valueOf:0,toString:0}});await api.poll();
  assert.equal(get('output').textContent,retainedBeforeTime);assert.equal(get('badge').textContent,'Connection lost');assert.equal(get('source').disabled,true);assert.match(get('notice').textContent,/Malformed page message/);
  await get('refresh').click();await settle();get('target').value=fixture.target;await get('target').emit('change');await settle();
  await submit('fixture.malformed');assert.match(get('notice').textContent,/Malformed runtime value/);assert.equal(api.state().submitting,false);
  await submit('fixture.throw');assert.match(get('output').textContent,/inert <script>text<\/script>/);assert.equal(get('output').querySelector('script'),null);
  // Event listeners for an element, window or document result; monitoring for an element only.
  const actionsOf=async source=>{await submit(source);await settle();const object=get('output').querySelectorAll('.native-console-object').at(-1);return {object,names:object.querySelector('.native-console-value-actions').querySelectorAll('button').map(node=>node.textContent)};};
  for(const [source,listeners,monitor] of [['fixture.window',true,false],['fixture.document',true,false],['fixture.map',false,false],['fixture.element',true,true],['fixture.array',false,false]]){
    const {names}=await actionsOf(source);
    assert.equal(names.includes('Event listeners'),listeners,`${source} Event listeners`);assert.equal(names.includes('Monitor events'),monitor,`${source} Monitor events`);
  }
  {const {object}=await actionsOf('fixture.window');const listed=object.querySelector('.native-console-value-actions').querySelectorAll('button').find(node=>node.textContent==='Event listeners');
    await listed.click();await settle();assert.equal(fixture.calls.at(-1).command.operation,'listeners');assert.equal(fixture.calls.at(-1).command.handle,'7');assert.match(object.textContent,/Registered event listeners/);assert.match(object.textContent,/click: ƒ onTap/);}
  {const {object}=await actionsOf('fixture.plain');await object.querySelector('.native-console-value-actions').querySelectorAll('button').find(node=>node.textContent==='Event listeners').click();await settle();
    assert.match(object.textContent,/Select an Element, document or window to inspect its listeners/,'Another object is refused by the runtime, in its words');}
  // A Map opens to its entries, each a key and a value; a symbol key and lone surrogates are named.
  {const {object}=await actionsOf('fixture.map');object.open=true;await object.emit('toggle');await settle();
    assert.match(object.textContent,/No own properties \+ prototype/);
    const inner=object.querySelectorAll('.native-console-object').find(node=>node.querySelector('summary').textContent==='Array(2)');inner.open=true;await inner.emit('toggle');await settle();
    assert.match(inner.textContent,/Entries 1–2/);assert.match(inner.textContent,/0: "a"=>1/);assert.match(inner.textContent,/=>"x\ufffd" \(1 lone surrogate shown as U\+FFFD\)/);
    const key=inner.querySelectorAll('.native-console-object').find(node=>node.querySelector('summary').textContent==='Object');key.open=true;await key.emit('toggle');await settle();
    assert.match(key.textContent,/Symbol\(k\ufffd\) \(1 lone surrogate shown as U\+FFFD\): 3/);assert.match(key.textContent,/Properties 1–16 \+ prototype/);assert.match(key.textContent,/\[\[PrimitiveValue\]\]: 4/);}
  api.logs({messages:[{level:'info',text:'half \ufffd',lone_surrogates:1,url:'',line:0,stack:'at \ufffd',stack_lone_surrogates:1,time:0}],dropped:0});await settle();
  assert.match(get('output').textContent,/half \ufffd \(1 lone surrogate shown as U\+FFFD\)/);
  // Every entry stays: 12,000 messages are all counted and searchable while
  // only the rows around the viewport are in the document, and scrolling
  // moves that window without dropping or repeating a row.
  {
    const scroll=get('scroll'),output=get('output'),row=20,viewport=400;let top=0;
    const content=()=>parseFloat(output.style.paddingTop||0)+parseFloat(output.style.paddingBottom||0)+output.children.reduce((sum,child)=>sum+child.getBoundingClientRect().height,0);
    Object.defineProperties(scroll,{clientHeight:{value:viewport,writable:true,configurable:true},scrollHeight:{get:content,configurable:true},
      scrollTop:{get:()=>top,set:next=>{top=Math.max(0,Math.min(next,content()-viewport));},configurable:true}});
    scroll.getBoundingClientRect=()=>({top:0,bottom:viewport,left:0,right:600,width:600,height:viewport});
    output.getBoundingClientRect=()=>({top:-top,bottom:content()-top,left:0,right:600,width:600,height:content()});
    const rect=Node.prototype.getBoundingClientRect;Node.prototype.getBoundingClientRect=()=>({top:0,bottom:row,left:0,right:600,width:600,height:row});
    const numbers=()=>output.children.map(child=>Number(child.textContent.match(/fixture message (\d+)/)?.[1]));
    const contiguous=list=>list.every((number,index)=>!index||number===list[index-1]+1);
    await get('clear').click();await settle();
    for(let i=0;i<12000;i+=1000)api.logs({messages:Array.from({length:1000},(_,j)=>({level:'info',text:`fixture message ${i+j}`,time:0})),dropped:0});
    await settle();
    assert.match(get('output-count').textContent,/^12,000 entries/);assert.equal(api.state().entries,12000);
    const drawn=()=>output.children.length<=2+(viewport+1600)/row;assert(drawn(),`only the window is rendered: ${output.children.length}`);
    assert.equal(numbers().at(-1),11999,'the newest message is in view');assert.equal(top,content()-viewport);assert(contiguous(numbers()));
    assert.equal(content(),12000*row,'the scroll extent covers every entry');
    scroll.scrollTop=6000*row;await scroll.emit('scroll');
    assert(numbers()[0]<=6000&&numbers().at(-1)>=6000+viewport/row,'the window covers the viewport');assert(contiguous(numbers()));assert(drawn());
    assert.equal(get('latest').hidden,false,'a reader away from the end is offered the latest output');
    api.logs({messages:[{level:'info',text:'fixture message 12000',time:0}],dropped:0});await settle();
    assert.equal(top,6000*row,'new output never moves a reader who scrolled up');assert.match(get('latest').textContent,/1 new/);
    get('filter').value='message 42';await get('filter').emit('input');await settle();
    assert.match(get('output-count').textContent,/^111 \/ 12,001 entries/,'search covers rows that are not rendered');
    await get('filter-close').click();await settle();
    scroll.scrollTop=0;await scroll.emit('scroll');assert.equal(numbers()[0],0,'the oldest message is still held');
    await get('latest').click();await settle();assert.equal(numbers().at(-1),12000);
    // A very tall entry counts as its own height, while entries never drawn
    // count as a typical one, so the scroll extent stays true.
    const tall=10000;
    Node.prototype.getBoundingClientRect=function(){const height=this.textContent.includes('fixture tall')?tall:row;return {top:0,bottom:height,left:0,right:600,width:600,height};};
    api.logs({messages:[{level:'info',text:'fixture tall',time:0}],dropped:0});await settle();
    assert.equal(content(),12001*row+tall,'one tall entry does not stretch the estimate for the others');
    // Past the layout extent the transcript is drawn compressed into it. A
    // short scroll moves the content by exactly its distance, a long one maps
    // onto the whole transcript, both ends stay reachable, and a scroll offset
    // that nears the top before the reader does moves back under them.
    const extent=40000,end=12001*row+tall-viewport;api.extent(extent);await get('latest').click();await settle();
    const atTop=()=>numbers()[Math.floor((top-parseFloat(output.style.paddingTop))/row)];
    assert.equal(content(),extent,'a compressed transcript fills the extent and no more');
    assert(output.children.at(-1).textContent.includes('fixture tall'),'following shows the newest entry');
    scroll.scrollTop=(extent-viewport)/2;await scroll.emit('scroll');
    let expected=end/2;assert.equal(atTop(),Math.floor(expected/row),'a scrollbar drag maps onto the whole transcript');assert(contiguous(numbers()));
    let resynced=false;
    for(let step=0;step<40;step+=1){
      const before=top;scroll.scrollTop=top-700;expected+=top-before;await scroll.emit('scroll');
      if(top>Math.max(0,before-700)+1)resynced=true;
      assert.equal(atTop(),Math.floor(expected/row),`step ${step}: a short scroll moves the content by exactly its distance`);
      assert(contiguous(numbers()));assert.equal(content(),extent);
    }
    assert(resynced&&expected>0,'a scroll offset near the top before the reader moves back under them');
    scroll.scrollTop=0;await scroll.emit('scroll');assert.equal(atTop(),0,'the oldest entry is reachable');
    scroll.scrollTop=1e9;await scroll.emit('scroll');
    assert(output.children.at(-1).textContent.includes('fixture tall'),'the newest entry is reachable');assert.equal(get('latest').hidden,true);
    api.extent(1<<24);await get('latest').click();await settle();assert.equal(content(),12001*row+tall,'a transcript that fits again is drawn whole');
    // A scroll the reader makes is never written over. A small scroll up
    // from the end stays put; rows measured while the reader scrolls move the
    // space around the drawn rows, not the reader or the extent; the scroll
    // offset takes that up once the scroll stands still, without moving what
    // the reader sees; and a scroll to either end of the extent reaches that
    // end of the transcript. Each step below is one frame of a scroll.
    const firstVisible=()=>{let y=parseFloat(output.style.paddingTop);for(const child of output.children){const height=child.getBoundingClientRect().height;if(y+height>top)return child.textContent;y+=height;}return null;};
    const covered=()=>{const start=parseFloat(output.style.paddingTop);return start<=top&&start+output.children.reduce((sum,child)=>sum+child.getBoundingClientRect().height,0)>=top+viewport;};
    const followed=top;scroll.scrollTop=top-10;await scroll.emit('scroll');
    assert.equal(top,followed-10,'a small scroll up from the end is not pulled back to it');
    Node.prototype.getBoundingClientRect=function(){const number=Number(this.textContent.match(/fixture message (\d+)/)?.[1]);const height=this.textContent.includes('fixture tall')?tall:number%97===0?2*row:row;return {top:0,bottom:height,left:0,right:600,width:600,height};};
    scroll.scrollTop=3000*row;await scroll.emit('scroll');frames();
    let wanted=top;const held=content();
    for(let step=0;step<40;step+=1){
      wanted=top-300;scroll.scrollTop=wanted;await scroll.emit('scroll');frames();
      assert.equal(top,wanted,`step ${step}: the layout never moves a scroll the reader is making`);
      assert.equal(content(),held,`step ${step}: nor the extent it scrolls through`);
      assert(covered(),`step ${step}: the drawn rows cover the viewport`);assert(contiguous(numbers()));
      // WebKit ends an animation that a newer scroll cancels, as Home cancels
      // PageDown, once the newer one has begun to move.
      if(step===20){await scroll.emit('scrollend');frames();assert.equal(top,wanted,'a scrollend while the scroll still moves does not end it');}
    }
    const seen=firstVisible();await scroll.emit('scrollend');frames(2);
    assert(top>wanted,'once the scroll stands still after its scrollend, the scroll offset takes up the rows measured above');
    assert.equal(firstVisible(),seen,'settling moves the scroll offset, not what the reader sees');
    while(top>0){scroll.scrollTop=top-300;await scroll.emit('scroll');frames();assert(covered(),'the drawn rows cover the viewport on the way up');}
    assert.equal(numbers()[0],0,'a scroll to the top reaches the first entry');assert.equal(parseFloat(output.style.paddingTop),0);
    // Where no scrollend comes, 300 ms without a scroll ends it.
    const climbed=content();frames(15);assert.equal(content(),climbed,'a scroll still for 240 ms is not over');
    frames(5);assert(content()>climbed,'a scroll still for 300 ms is over, and the extent takes up the rows measured on the way');
    // A scroll down to the end of the extent, as End makes, shows the end of
    // the transcript although rows measured on the way grew it, and lands on
    // the end once it stands still.
    const descent=content();
    while(top<descent-viewport){
      scroll.scrollTop=top+3000;await scroll.emit('scroll');frames();
      assert.equal(content(),descent,'the extent stays while the reader scrolls down');assert(covered(),'the drawn rows cover the viewport on the way down');assert(contiguous(numbers()));
    }
    assert(output.children.at(-1).textContent.includes('fixture tall'),'the end of the extent shows the end of the transcript');
    await scroll.emit('scrollend');frames(2);
    assert(content()>descent,'rows measured on the way down grew the transcript');
    assert.equal(top,content()-viewport,'a scroll down to the end of the extent lands on the end of the transcript');
    const quiet=()=>frames(20);
    scroll.scrollTop=top-2000;await scroll.emit('scroll');quiet();
    scroll.scrollTop=content()-viewport-20;await scroll.emit('scroll');quiet();
    assert.equal(top,content()-viewport,'a scroll down that ends within reach of the end lands on it');
    scroll.scrollTop=top-20;await scroll.emit('scroll');quiet();
    assert.equal(top,content()-viewport-20,'a scroll up from the end is never pulled back, even once it settles');
    // Home, End, Command-Up and Command-Down put the transcript at that edge
    // in one write and ask the engine for no animation. Other keys, and these
    // with another modifier, are left to the engine. Each step first lets the
    // edge the key before it holds go.
    const offset=Object.getOwnPropertyDescriptor(scroll,'scrollTop');let writes=0;
    Object.defineProperty(scroll,'scrollTop',{get:offset.get,set(value){++writes;offset.set(value);},configurable:true});
    const engine=async to=>{offset.set(to);await scroll.emit('scroll');await scroll.emit('scrollend');};
    scroll.scrollTo=()=>assert.fail('an edge key asks the engine for no scroll');
    const press=async(key,modifiers={})=>{let prevented=false;await scroll.emit('keydown',{key,altKey:false,ctrlKey:false,shiftKey:false,metaKey:false,defaultPrevented:false,...modifiers,preventDefault(){prevented=true;}});return prevented;};
    for(const [key,modifiers,edge,name] of [['Home',{},()=>0,'Home'],['End',{},()=>content()-viewport,'End'],['ArrowUp',{metaKey:true},()=>0,'Command-Up'],['ArrowDown',{metaKey:true},()=>content()-viewport,'Command-Down']]){
      frames(20);await engine(content()/2);frames(20);writes=0;
      assert.equal(await press(key,modifiers),true,`${name} is the transcript's own`);
      assert.deepEqual([top,writes],[edge(),1],`${name} puts the transcript at that edge in one write`);
    }
    frames(20);await engine(content()/2);frames(20);writes=0;
    for(const [key,modifiers] of [['Home',{shiftKey:true}],['End',{altKey:true}],['End',{ctrlKey:true}],['ArrowUp',{}],['PageDown',{}],['ArrowDown',{metaKey:true,shiftKey:true}],['Home',{defaultPrevented:true}]])
      assert.equal(await press(key,modifiers),false,`${key} with ${JSON.stringify(modifiers)} is left to the engine`);
    assert.equal(writes,0,'a key left to the engine moves nothing');
    // WebKit fires scrollend after each step of its own keyboard scroll, and
    // takes one more step after a write, on its own path. Home pressed while
    // one still moves, over rows whose heights the estimate missed, lands on
    // the first entry in one write, that step goes back to it, and frames
    // that pass leave it there. The edge is held for 300 ms, or until a key,
    // wheel, pointer or touch on the transcript, and End follows new entries.
    Node.prototype.getBoundingClientRect=function(){const height=this.textContent.includes('fixture tall')?tall:row+0.109375;return {top:0,bottom:height,left:0,right:600,width:600,height};};
    await get('latest').click();await settle();frames(20);
    for(const step of [240,270,290])await engine(top-step);
    writes=0;await press('Home');
    assert.deepEqual([top,writes],[0,1],'Home during a scroll still under way lands on the first entry in one write');
    await engine(content()/2);frames(40);
    assert.deepEqual([top,writes,numbers()[0]],[0,2,0],'the step the engine takes after the write goes back to the first entry, and frames leave it there');
    await engine(500);assert.equal(top,500,'a scroll once the edge has held for 300 ms is the reader\'s');
    for(const type of ['wheel','pointerdown','touchstart','keydown']){
      await press('Home');await scroll.emit(type,{key:'ArrowDown',altKey:false,ctrlKey:false,shiftKey:false,metaKey:false,preventDefault(){}});await engine(700);
      assert.equal(top,700,`a ${type} on the transcript lets the edge go`);
    }
    frames(20);for(const step of [240,270,290])await engine(top+step);
    await press('End');await engine(content()/3);frames(40);
    assert.equal(top,content()-viewport,'End during a scroll still under way lands on the end, and the step after goes back to it');
    api.logs({messages:[{level:'info',text:'fixture message after End',time:0}],dropped:0});await settle();frames(4);
    assert(output.children.at(-1).textContent.includes('fixture message after End')&&top===content()-viewport,'End follows new entries again');assert.equal(get('latest').hidden,true);
    delete scroll.scrollTo;Object.defineProperty(scroll,'scrollTop',offset);
    await get('latest').click();await settle();
    Node.prototype.getBoundingClientRect=rect;delete scroll.getBoundingClientRect;delete output.getBoundingClientRect;
    Object.defineProperties(scroll,{clientHeight:{value:1e9,writable:true,configurable:true},scrollHeight:{value:100,writable:true,configurable:true},scrollTop:{value:0,writable:true,configurable:true}});
  }
  get('filter').value='no-such-value';await get('filter').emit('input');assert.equal(get('no-matches').hidden,false);await get('filter-close').click();assert.equal(get('no-matches').hidden,true);
  await get('clear').click();assert.equal(get('output').children.length,0);assert.equal(get('empty').hidden,false);assert.equal(copies,0);
  // A word of more than 4096 code units is drawn as runs of at most that
  // many, each ending on a grapheme boundary and the next after a <wbr>, in
  // a span that breaks anywhere; the message reads as one text. Text with
  // spaces stays one text node however long, and a short message is one.
  {
    const word='a'.repeat(4095)+'\u{1F44D}\u{1F3FD}'+'b'.repeat(4091)+'e\u0301'+'c'.repeat(5000),mixed='lead words '+'d'.repeat(5000)+' tail'+' words'.repeat(1000);
    api.logs({messages:[{level:'info',text:word,time:0},{level:'info',text:mixed,time:0},{level:'info',text:'short',time:0}],dropped:0});await settle();
    const [pre,both,short]=get('output').querySelectorAll('pre').slice(-3),[span]=pre.children,runs=span.children.filter(child=>child.tagName==='text').map(child=>child.textContent);
    assert.equal(pre.textContent,word,'a long word reads as one text');
    assert(pre.children.length===1&&span.className==='native-console-word','a long word is drawn in a span that breaks anywhere');
    assert(span.children.every((child,index)=>child.tagName===(index%2?'wbr':'text')),`runs alternate with <wbr>: ${span.children.map(child=>child.tagName)}`);
    assert(runs.length===4&&runs.every(run=>run.length<=4096),`a long word is drawn in bounded runs: ${runs.map(run=>run.length)}`);
    assert.equal(runs[0],'a'.repeat(4095),'a run ends before an emoji it would split');
    assert(runs[1].startsWith('\u{1F44D}\u{1F3FD}')&&runs[2].startsWith('e\u0301'),'a run starts at a grapheme, never inside one');
    assert.equal(both.textContent,mixed,'a message with a long word among others reads as one text');
    assert.deepEqual(both.children.map(child=>child.tagName==='text'?child.textContent.length:child.className),[11,'native-console-word',6005],'only the long word is split; the text around it stays whole');
    assert.equal(short.children.length,1,'a short message is one text');
    await get('clear').click();
  }
  get('source').value='reconnect draft';const oldSession=fixture.session;await get('stop').click();await settle();await get('start').click();await settle();assert.notEqual(fixture.session,oldSession);assert.equal(get('source').value,'reconnect draft');assert.equal(get('target').value,'');
  const broken=createConsoleFixture();const request={url:'/api/native-console/actions',async *[Symbol.asyncIterator](){yield '{malformed';}},reply={destroyed:false,writeHead(status){this.status=status;},end(text){this.text=text;}};assert.equal(await broken.handle(request,reply),true);assert.equal(reply.status,500);assert.equal(broken.errors.length,1);
  const wrong={url:'/api/native-console/actions',async *[Symbol.asyncIterator](){yield JSON.stringify({action:'runtime',session_id:'wrong',target_id:'101',command:{operation:'poll'}});}};await broken.handle(wrong,reply);assert.equal(reply.status,500);assert.equal(broken.receipts.at(-1).phase,'failed');assert.equal(broken.errors.length,2);
  // Opening without a usable Console focuses the unavailable state's own action
  // and leaves Session settings closed, but only while that state is visible
  // and no live document is offered; otherwise the settings stay reachable.
  runInNewContext(parts+source.replace(/\}\)\(\);\s*$/, 'globalThis.focusConsole = {focusPrompt, set: next => {({session, available, documentSource, liveAvailable, checking} = {session, available, documentSource, liveAvailable, checking, ...next});}};})();'),context);
  const focusConsole=context.focusConsole;
  const prompt=(state,emptyHidden)=>{focusConsole.set({session:null,available:false,documentSource:'disposable',liveAvailable:false,checking:false,...state});
    get('empty').hidden=emptyHidden;get('connection').open=false;document.activeElement=null;focusConsole.focusPrompt();return {open:get('connection').open,focus:document.activeElement};};
  let opened=prompt({},false);assert.equal(opened.open,false,'Unavailable empty state is not covered by settings');assert.equal(opened.focus,get('empty-action'));
  opened=prompt({},true);assert.equal(opened.open,true,'Transcript rows hide the empty state, so settings carry Check availability');assert.equal(opened.focus,get('check'));
  opened=prompt({liveAvailable:true},false);assert.equal(opened.open,true,'A live document is chosen in the settings');
  opened=prompt({available:true},false);assert.equal(opened.open,true);assert.equal(opened.focus,get('url'));
  console.log('PASS Console serialized command/result identity, editable drafts, bounded property paging, shrink/regrowth and focus, held-poll Clear epochs, atomic malformed-poll/timestamp recovery without coercion, inert rendering, retry/reconnect, fixture error receipts, and a windowed transcript that keeps and searches every entry, sizes unseen rows by the median and compresses past the layout extent (DOM fixture; not rendered QA)');
}
