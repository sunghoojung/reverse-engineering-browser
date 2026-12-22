#!/usr/bin/env node
// Real dialog/controller routes with authored evidence and an in-memory DOM.
// Offline controller coverage only; CDP browser lanes have been removed.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {runInNewContext} from 'node:vm';
import {network,savedRequests} from './saved-traffic-fixture.mjs';
import formats from '../apps/research-ui/captured_export_formats.js';
const code=(await Promise.all(['traffic_view.js','traffic_view_rows.js','traffic_view_coverage.js','traffic_copy.js','captured_client_templates.js','captured_client.js','captured_export_dialog.js','captured_export_formats.js'].map(name=>readFile(new URL('../apps/research-ui/'+name,import.meta.url),'utf8')))).join('\n');
const schema={data:{__schema:{queryType:{name:'Query'},mutationType:null,subscriptionType:null,types:[{kind:'SCALAR',name:'String',description:null},{kind:'OBJECT',name:'Query',description:'synthetic schema',interfaces:[],fields:[{name:'hello',description:null,args:[],type:{kind:'SCALAR',name:'String',ofType:null},isDeprecated:false,deprecationReason:null}]}],directives:[]}}};
class Node {
  constructor(dataset={}){this.dataset=dataset;this.events={};this.children=[];this.disabled=false;this.files=[];this.options=[];this.textContent='';this.open=false;this.focused=false;}
  set value(value){this._value=value;if(this.isFile&&value==='')this.files=[];}get value(){return this._value;}
  addEventListener(event,handler){this.events[event]=handler;}
  click(){if(!this.disabled)return this.events.click?.({currentTarget:this});}
  append(...nodes){this.children.push(...nodes);}replaceChildren(...nodes){this.children=nodes;}remove(){}focus(){this.focused=true;}
  close(){this.open=false;this.events.close?.();}showModal(){this.open=true;}
  querySelector(selector){return this.options.find(option=>selector==='[value="'+option.value+'"]');}
}
function harness(native=false){
  const fields=Object.fromEntries(['format','provider','source','file','scope','policy','destination','submit','close','cancel','note','status','format-field','provider-field','scope-field','policy-field','source-field','file-field'].map(name=>[name,new Node()]));fields.file.isFile=true;
  fields.source.options=['capture','file'].map(value=>({value}));fields.format.options=['traffic_har','json','client','har','sdl'].map(value=>({value}));fields.destination.options=['save','copy'].map(value=>({value}));
  fields.scope.options=['selected','list'].map(value=>({value}));fields.policy.options=['raw','credentials_withheld','redacted_copy'].map(value=>({value}));
  const dialog=new Node(),title=new Node(),context=new Node(),triggers={capture:new Node({exportOpen:'capture'}),run:new Node({exportOpen:'run'})};
  dialog.querySelector=selector=>fields[selector.slice(13,-1)];
  const downloads=[],clips=[],bridges=[],notices=[],filenames=[],hrefs=[],harSaves=[],fetches=[],trafficReads=[];let bridgeResult={status:'saved'},clipboardError=false,bridgeWait=null;
  let traffic=null,harResult={status:'saved',complete:true,entries:3},harAnswer={status:200,body:{log:{entries:[{}],_reb:{complete:true}}}};
  const document={querySelector:key=>({'#captured-export-dialog':dialog,'#captured-export-title':title,'#captured-export-context':context})[key],querySelectorAll:key=>key==='[data-export-open]'?Object.values(triggers):[],createElement:()=>{const link=new Node();link.click=()=>{filenames.push(link.download);hrefs.push(link.href);};return link;},body:new Node(),documentElement:{classList:{contains:()=>native}},events:{},addEventListener(name,handler){this.events[name]=handler;}};
  const globals={TextEncoder,TextDecoder,Uint8Array,URLSearchParams,URL:class extends URL{static createObjectURL(blob){downloads.push(blob);return 'blob:authored';}static revokeObjectURL(){}},Blob,atob,btoa,setTimeout:()=>0,document,navigator:{clipboard:{writeText:async text=>{if(clipboardError)throw Error('authored clipboard denial');clips.push(text);}}},webkit:{messageHandlers:{rebClientProjectExport:{postMessage:async payload=>{bridges.push(payload);if(bridgeWait)await bridgeWait;return bridgeResult;}},
    rebRequestExport:{postMessage:async payload=>{harSaves.push(payload);return harResult;}}}},
    fetch:async (url,init)=>{fetches.push(url);const text=typeof harAnswer.body==='string'?harAnswer.body:JSON.stringify(harAnswer.body);return {ok:harAnswer.status===200,status:harAnswer.status,text:async()=>text};}};
  const api=runInNewContext(code+'\n;({installCapturedExportDialog,capturedClientCapture,capturedClientRun})',globals);
  const fixture=network(),row=fixture.requests[0];row.protocol='h2';row.started_monotonic_ms=1000;
  row.request.headers=[['X-Private','synthetic-secret']];row.response.headers=[['Content-Type','application/json']];row.response.body.base64='';row.response.body.text=JSON.stringify(schema);
  const a=value=>({state:'available',value}),u=()=>({state:'unavailable'});
  row.timing_evidence={format:'reb-network-timing-v1',request_monotonic_seconds:a(1),request_wall_seconds:a(1700000000),response_monotonic_seconds:a(1.06),completion_monotonic_seconds:a(1.1),response_observed:true,completion_observed:true,response_source:'responseReceived',completion_source:'loadingFinished',duplicate_response:false,duplicate_completion:false,response_after_completion:false,resource_timing:{state:'available',fields:{requestTime:a(1.005),proxyStart:u(),proxyEnd:u(),workerStart:u(),dnsStart:a(1),dnsEnd:a(3),connectStart:a(4),connectEnd:a(10),sslStart:a(5),sslEnd:a(9),sendStart:a(12),sendEnd:a(13),receiveHeadersStart:a(40),receiveHeadersEnd:a(45)}}};
  let selected=savedRequests(fixture)[0];const captured=api.capturedClientCapture(selected);
  const run={id:7,started_at_ms:123,request:{...captured.input,headers:captured.input.headers.map(([name,value])=>({name,value}))},response:{status:200,headers:[],body:'synthetic-secret'}};run.resolved_request=run.request;
  const options={getCaptureRequest:()=>{if(!selected)throw Error('Expired capture');return selected;},getRun:()=>run,getRunCapture:()=>null,contextKey:()=> 'ctx',notice:message=>notices.push(message),
    getTrafficExport:id=>{trafficReads.push(id);return traffic&&JSON.parse(JSON.stringify(traffic));}};
  const workflow=api.installCapturedExportDialog(options);
  const set=(name,value)=>{fields[name].value=value;fields[name].events.change();};
  const open=(kind='capture')=>{if(dialog.open)workflow.close();triggers[kind].click();assert(dialog.open);};
  return {api,captured,selected,fields,dialog,triggers,downloads,clips,bridges,notices,filenames,hrefs,harSaves,fetches,trafficReads,workflow,document,set,open,
    expire(){selected=null;workflow.sync();},setBridge(value){bridgeResult=value;},setClipboardError(value){clipboardError=value;},holdBridge(promise){bridgeWait=promise;},
    setTraffic(value){traffic=value;},setHarResult(value){harResult=value;},setHarAnswer(value){harAnswer=value;}};
}
// HTML dialog.close() queues its close event. A new opening can own the dialog
// before that event arrives; the old event must not erase its capture or file.
for(const native of [false,true]){
  const h=harness(native),f=h.fields,closed=[];
  h.dialog.close=()=>{h.dialog.open=false;closed.push(()=>h.dialog.events.close?.());};
  const flushClose=()=>{assert(closed.length>0);closed.splice(0).forEach(deliver=>deliver());h.workflow.sync();};
  const count=()=>h.downloads.length+h.clips.length+h.bridges.length;
  const bytes=new TextEncoder().encode(JSON.stringify(schema));
  h.open();h.set('format','sdl');h.set('source','file');
  f.file.files=[{size:bytes.length,arrayBuffer:async()=>bytes.buffer}];await f.file.events.change();
  await f.submit.click();assert.equal(count(),1);
  h.open();assert.equal(f.format.value,'json');assert.equal(f.policy.value,'raw');
  flushClose();
  assert(h.dialog.open&&!f.submit.disabled,'A queued close cannot invalidate a reopened capture');
  assert(f.format.options.filter(option=>option.value!=='traffic_har').every(option=>!option.disabled),'A reopened capture retains every capture export format');
  assert(f.format.options[0].hidden,'Traffic HAR needs the request index');
  assert.equal(f.status.textContent,'');
  h.set('format','client');await f.submit.click();assert.equal(count(),2);
  const project=native?Buffer.from(h.bridges.at(-1).base64,'base64'):Buffer.from(await h.downloads.at(-1).arrayBuffer());
  assert(project.includes(Buffer.from('src/client.mjs')),'The reopened selection still exports a client project');

  h.open();h.set('format','sdl');h.set('source','file');
  let release;const file={size:bytes.length,arrayBuffer:()=>new Promise(resolve=>{release=resolve;})};
  f.file.files=[file];const reading=f.file.events.change();assert(f.submit.disabled);
  flushClose();assert.equal(f.file.files[0],file,'An old close cannot clear a new local file selection');
  release(bytes.buffer);await reading;assert(!f.submit.disabled,'An old close cannot cancel a new local file read');
  await f.submit.click();assert.equal(count(),3);

  if(native){
    h.open();h.set('format','client');let finish;h.holdBridge(new Promise(resolve=>{finish=resolve;}));
    const saving=f.submit.click();assert(f.close.disabled&&f.cancel.disabled);
    flushClose();assert(f.close.disabled&&f.cancel.disabled&&f.submit.disabled,'An old close cannot release an active native save');
    finish();await saving;assert.match(f.status.textContent,/saved locally/);assert.equal(count(),4);
  }
  h.workflow.close();flushClose();assert(!h.dialog.open);assert.equal(f.file.files.length,0);
}
for(const native of [false,true]){
  const h=harness(native),f=h.fields,before=JSON.stringify(h.selected.captureRecord);
  const count=()=>h.downloads.length+h.clips.length+h.bridges.length;
  h.open();assert.equal(count(),0);assert.equal(f.policy.value,'raw','Export defaults to the evidence as seen');assert.equal(f.format.value,'json');assert(f['provider-field'].hidden);assert(f['source-field'].hidden);assert(f['scope-field'].hidden);assert.equal(f.destination.value,native?'copy':'save');
  assert(f.policy.querySelector('[value="credentials_withheld"]').hidden,'Withholding is the backend HAR policy only');
  await f.submit.click();let text=native?h.clips.at(-1):await h.downloads.at(-1).text();assert(text.includes('synthetic-secret'));
  h.set('policy','redacted_copy');await f.submit.click();text=native?h.clips.at(-1):await h.downloads.at(-1).text();assert(!text.includes('synthetic-secret'));
  h.set('policy','raw');
  if(!native){h.set('destination','copy');await f.submit.click();assert(h.clips.at(-1).includes('synthetic-secret'));}
  h.workflow.close();assert(h.triggers.capture.focused);
  for(const provider of ['standard','requests','httpx'])for(const mode of ['raw','redacted_copy']){
    h.open();h.set('format','client');h.set('provider',provider);h.set('policy',mode);assert(!f['provider-field'].hidden);assert.equal(f.destination.value,'save');assert(f.destination.options[1].disabled);
    await f.submit.click();const bytes=native?Buffer.from(h.bridges.at(-1).base64,'base64'):Buffer.from(await h.downloads.at(-1).arrayBuffer());
    const expected=provider==='standard'?null:formats.pythonProject(h.captured,mode,provider);if(expected)assert.deepEqual(bytes,Buffer.from(expected.bytes));else assert(bytes.includes(Buffer.from('src/client.mjs')));
    h.open('run');assert.equal(f.format.value,'client');assert(f.format.options.filter(option=>option.value!=='client').every(option=>option.disabled));h.set('provider',provider);h.set('policy',mode);await f.submit.click();
    const runBytes=native?Buffer.from(h.bridges.at(-1).base64,'base64'):Buffer.from(await h.downloads.at(-1).arrayBuffer());assert(runBytes.includes(Buffer.from('evidence/repeater-run.json')));
  }
  for(const mode of ['raw','redacted_copy']){h.open();h.set('format','har');h.set('policy',mode);await f.submit.click();text=native?h.clips.at(-1):await h.downloads.at(-1).text();assert.equal(JSON.parse(text).log.entries[0]._reb.mode,mode);if(mode==='redacted_copy')assert(!text.includes('synthetic-secret'));}
  h.open();h.set('format','sdl');assert(f['policy-field'].hidden);assert(!f['source-field'].hidden);await f.submit.click();text=native?h.clips.at(-1):await h.downloads.at(-1).text();assert.match(text,/type Query/);assert.match(text,/# Saved REB identity:/);
  assert.equal(JSON.stringify(h.selected.captureRecord),before,'Export never rewrites retained data');
  let previous=count();h.selected.captureRecord.response.body.truncated=true;h.open();h.set('format','sdl');await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/complete retained HTTP 200/);h.selected.captureRecord.response.body.truncated=false;
  const timing=JSON.parse(JSON.stringify(h.selected.captureRecord.timing_evidence));
  for(const mutate of [t=>t.response_observed='false',t=>t.duplicate_response=0,t=>t.extra=true,t=>delete t.completion_observed,t=>t.request_wall_seconds.value='1700000000',t=>t.resource_timing.fields.sendStart.value=Infinity]){
    h.selected.captureRecord.timing_evidence=JSON.parse(JSON.stringify(timing));mutate(h.selected.captureRecord.timing_evidence);h.open();h.set('format','har');await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/HAR export unsupported/);
  }
  h.selected.captureRecord.timing_evidence=timing;
  let reads=0;
  function selectFile(text,size){const bytes=new TextEncoder().encode(text);f.file.files=[{name:'../../ignored.graphql',size:size??bytes.length,arrayBuffer:async()=>{reads++;return bytes.buffer;}}];return f.file.events.change();}
  h.open();h.set('format','sdl');h.set('source','file');assert(f.submit.disabled);await selectFile(JSON.stringify(schema));assert.equal(count(),previous,'File choice prepares locally but never exports');assert.equal(reads,1);await f.submit.click();assert.equal(count(),++previous);assert.equal(reads,1);if(!native)assert.equal(h.filenames.at(-1),'schema.graphql');
  for(const invalid of ['{}','{"a":1,"a":2}','{"data":',JSON.stringify({...schema,errors:[{message:'partial'}]})]){await selectFile(invalid);await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/Local file failed/);}
  await selectFile('{}',1048577);assert(f.submit.disabled);await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/1 MiB/);
  let release;f.file.files=[{size:2,arrayBuffer:()=>new Promise(done=>{release=done;})}];const pending=f.file.events.change();assert(f.submit.disabled);await f.submit.click();assert.equal(count(),previous);f.cancel.click();assert(!h.dialog.open);release(new TextEncoder().encode(JSON.stringify(schema)).buffer);await pending;assert.equal(count(),previous,'Cancel discards late file reads');assert(h.triggers.capture.focused);
  h.open();h.selected.captureRecord.request.body.text+='changed';h.workflow.sync();assert(f.submit.disabled);assert.match(f.status.textContent,/changed or expired/);await f.submit.click();assert.equal(count(),previous);
  h.open();let prevented=false;h.dialog.events.cancel({preventDefault(){prevented=true;}});assert(prevented&&!h.dialog.open);assert(h.triggers.capture.focused);
  if(native){h.open();h.set('format','client');let done;h.holdBridge(new Promise(resolve=>{done=resolve;}));const saving=f.submit.click();assert(f.cancel.disabled&&f.close.disabled);h.workflow.close();assert(h.dialog.open,'Cannot claim cancellation after native handoff');h.setBridge({status:'canceled'});done();await saving;assert.match(f.status.textContent,/canceled/);h.holdBridge(null);}
  h.open();h.set('format','json');h.set('destination','copy');h.setClipboardError(true);await f.submit.click();assert.match(f.status.textContent,/authored clipboard denial/);h.setClipboardError(false);
  previous=count();h.expire();assert(f.submit.disabled&&!h.triggers.capture.disabled);h.set('format','sdl');h.set('source','file');await selectFile(JSON.stringify(schema));await f.submit.click();assert.equal(count(),++previous);h.open();assert.equal(f.format.value,'sdl');assert.equal(f.source.value,'file');assert(f.submit.disabled,'Closing clears prepared schema');assert(f.format.options.filter(o=>o.value!=='sdl').every(o=>o.disabled));await selectFile(JSON.stringify(schema));await f.submit.click();assert.equal(count(),++previous);assert.equal(h.notices.length,0,'Export status stays in the dialog, not unrelated navigation');
}
// Native Traffic rows carry no captureRecord. Without one the dialog offers only
// local-file SDL: no hidden-but-disabled format choice and an explicit reason.
{
  const h=harness(false),f=h.fields;h.expire();h.open();
  assert.equal(f.format.value,'sdl');assert.equal(f.source.value,'file');
  assert(f['format-field'].hidden&&f['source-field'].hidden,'A single possible mode is not presented as a choice');
  assert(f.format.options.filter(option=>option.value!=='sdl').every(option=>option.hidden&&option.disabled),'Capture-only formats are not offered');
  assert(f.source.options.find(option=>option.value==='capture').hidden,'Selected response is not offered');
  const context=h.document.querySelector('#captured-export-context').textContent;
  assert.match(context,/no request index to export from/);assert.doesNotMatch(context,/CDP|debugger/i);
  assert.equal(h.document.querySelector('#captured-export-title').textContent,'Export GraphQL schema');
}
// Traffic rows export as the backend's HAR: the exact selected row, or the list's
// query pinned to the index position it was read at. Raw asks for credential values.
for(const native of [false,true]){
  const h=harness(native),f=h.fields;h.expire();
  const list={query:'sort=capture&order=desc&q=api',through:'41',matching:3,filtered:true};
  h.setTraffic({selected:{id:'R7',label:'GET https://a.test/x'},list});h.open();
  assert.equal(f.format.value,'traffic_har');assert.equal(f.policy.value,'raw');assert.equal(f.scope.value,'list');assert.equal(f.destination.value,'save');
  assert(!f['format-field'].hidden&&!f['scope-field'].hidden&&!f['policy-field'].hidden);
  assert.equal(h.document.querySelector('#captured-export-title').textContent,'Export Traffic');
  assert.equal(h.document.querySelector('#captured-export-context').textContent,'Selected: GET https://a.test/x');
  assert.equal(f.scope.querySelector('[value="list"]').textContent,'Filtered list · 3 requests');
  assert(f.policy.querySelector('[value="redacted_copy"]').hidden&&!f.policy.querySelector('[value="credentials_withheld"]').hidden,'The backend withholds credentials; it does not redact');
  assert(f.destination.querySelector('[value="copy"]').disabled,'A list streams to a file, never the clipboard');
  assert(!f.submit.disabled);
  await f.submit.click();
  const listQuery='sort=capture&order=desc&q=api&through=41&credential_values=1';
  if(native){assert.deepEqual({...h.harSaves.at(-1)},{format:'reb-request-har-save-v1',query:listQuery,filename:'requests.raw.har'});assert.match(f.status.textContent,/Saved 3 HAR entries locally/);}
  else{assert.equal(h.hrefs.at(-1),'/api/requests/har?'+listQuery,f.status.textContent);assert.equal(h.filenames.at(-1),'requests.raw.har');assert.match(f.status.textContent,/log\._reb\.complete/);}
  h.set('policy','credentials_withheld');await f.submit.click();
  const withheld='sort=capture&order=desc&q=api&through=41';
  if(native)assert.deepEqual({...h.harSaves.at(-1)},{format:'reb-request-har-save-v1',query:withheld,filename:'requests.credentials-withheld.har'});
  else{assert.equal(h.hrefs.at(-1),'/api/requests/har?'+withheld);assert.equal(h.filenames.at(-1),'requests.credentials-withheld.har');}
  if(native){h.setHarResult({status:'saved',complete:false,entries:1,error:'the store was replaced'});await f.submit.click();assert.match(f.status.textContent,/incomplete: the store was replaced/);assert.equal(f.status.dataset.kind,'error');
    // A whole archive whose entries lack something is saved, and says how many.
    h.setHarResult({status:'saved',complete:false,entries:3,incomplete_entries:2});await f.submit.click();assert.match(f.status.textContent,/Saved 3 HAR entries locally\. 2 entries lack something/);assert.notEqual(f.status.dataset.kind,'error');
    h.setHarResult({status:'canceled'});await f.submit.click();assert.match(f.status.textContent,/canceled/);h.setHarResult({status:'saved',complete:true,entries:1});}
  h.set('scope','selected');h.set('policy','raw');assert(!f.destination.querySelector('[value="copy"]').disabled);h.set('destination','copy');
  await f.submit.click();assert.equal(h.fetches.at(-1),'/api/requests/har?rows=R7&credential_values=1');assert.match(h.clips.at(-1),/"complete":true/);assert.match(f.status.textContent,/Copied locally/);
  const copies=h.clips.length;
  h.setHarAnswer({status:200,body:{log:{entries:[],_reb:{complete:false,error:'the row could not be read'}}}});await f.submit.click();assert.equal(h.clips.length,copies);assert.match(f.status.textContent,/the row could not be read/);
  h.setHarAnswer({status:200,body:{log:{entries:[{}],_reb:{complete:false,error:null,incomplete_entries:1}}}});await f.submit.click();assert.equal(h.clips.length,copies+1);assert.match(f.status.textContent,/Copied locally\. 1 entry lacks something/);
  h.setHarAnswer({status:404,body:{error:'No request row has ID R7'}});await f.submit.click();assert.equal(h.clips.length,copies+1);assert.match(f.status.textContent,/No request row has ID R7/);
  h.setHarAnswer({status:200,body:{log:{entries:[{}],_reb:{complete:true}}}});
  h.set('scope','list');assert.equal(f.destination.value,'save','The list moves the destination back to a file');
  h.workflow.close();
  // The row menu's Export HAR… names its row and starts on it.
  const opener=new Node();h.workflow.openTraffic(opener,'R9');assert.equal(h.trafficReads.at(-1),'R9');assert.equal(f.scope.value,'selected');
  h.workflow.close();assert(opener.focused);
  // Before the index answers this list's query, only the selected row exports.
  h.setTraffic({selected:{id:'R7',label:'GET /x'},list:null});h.open();
  assert.equal(f.scope.value,'selected');assert(f.scope.querySelector('[value="list"]').hidden);
  h.setTraffic({selected:null,list:{...list,filtered:false,matching:1}});h.open();
  assert.equal(f.scope.value,'list');assert(f.scope.querySelector('[value="selected"]').hidden);assert.equal(f.scope.querySelector('[value="list"]').textContent,'All requests · 1 request');
  assert.match(h.document.querySelector('#captured-export-context').textContent,/No request is selected/);
  h.workflow.close();
}
const html=await readFile(new URL('../apps/research-ui/index.html',import.meta.url),'utf8');
for(const token of ['data-export-open="capture"','data-export-format','data-export-scope','data-export-policy','data-export-file','captured_export_formats.js','traffic_copy.js','value="traffic_har"','value="credentials_withheld"'])assert(html.includes(token));
assert.match(html,/<select data-export-policy><option value="raw">/,'Raw is the first and default data policy');
assert(!html.includes('data-export-open="run"'), 'The retired live repeater has no export action in the shipped UI');
assert.match(html,/<button id="open-captured-export" type="button" data-export-open="capture"/,'Traffic export uses the compact toolbar button, not inspector exchange-button height');
console.log('PASS compact export dialog: raw default, Traffic HAR of the selected row or the pinned list with credential values asked for or withheld, explicit modes and destinations, runtime/capture/run parity, local file preparation without automatic output, exact-source invalidation, strict timing/schema/size bounds, cancel and focus return, native handoff and clipboard failure');
