#!/usr/bin/env node
// Real dialog/controller routes with authored evidence and an in-memory DOM.
// Offline controller coverage only; CDP browser lanes have been removed.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {runInNewContext} from 'node:vm';
const code=(await Promise.all(['traffic_view.js','traffic_view_rows.js','traffic_view_coverage.js','traffic_copy.js','captured_client_templates.js','captured_client.js','captured_export_dialog.js','captured_export_formats.js'].map(name=>readFile(new URL('../apps/research-ui/'+name,import.meta.url),'utf8')))).join('\n');
const schema={data:{__schema:{queryType:{name:'Query'},mutationType:null,subscriptionType:null,types:[{kind:'SCALAR',name:'String',description:null},{kind:'OBJECT',name:'Query',description:'synthetic schema',interfaces:[],fields:[{name:'hello',description:null,args:[],type:{kind:'SCALAR',name:'String',ofType:null},isDeprecated:false,deprecationReason:null}]}],directives:[]}}};
class Node {
  constructor(){this.dataset={};this.events={};this.children=[];this.disabled=false;this.files=[];this.options=[];this.textContent='';this.open=false;this.focused=false;}
  set value(value){this._value=value;if(this.isFile&&value==='')this.files=[];}get value(){return this._value;}
  addEventListener(event,handler){this.events[event]=handler;}
  click(){if(!this.disabled)return this.events.click?.({currentTarget:this});}
  append(...nodes){this.children.push(...nodes);}replaceChildren(...nodes){this.children=nodes;}remove(){}focus(){this.focused=true;}
  close(){this.open=false;this.events.close?.();}showModal(){this.open=true;}
  querySelector(selector){return this.options.find(option=>selector==='[value="'+option.value+'"]');}
}
function harness(native=false){
  const fields=Object.fromEntries(['format','file','scope','policy','destination','submit','close','cancel','note','status','format-field','file-field','scope-field','policy-field'].map(name=>[name,new Node()]));fields.file.isFile=true;
  fields.format.options=['traffic_har','sdl'].map(value=>({value}));fields.destination.options=['save','copy'].map(value=>({value}));
  fields.scope.options=['selected','list'].map(value=>({value}));fields.policy.options=['raw','credentials_withheld'].map(value=>({value}));
  const dialog=new Node(),title=new Node(),context=new Node(),trigger=new Node();
  dialog.querySelector=selector=>fields[selector.slice(13,-1)];
  const downloads=[],clips=[],notices=[],filenames=[],hrefs=[],harSaves=[],fetches=[],trafficReads=[];let clipboardError=false,harWait=null;
  let traffic=null,harResult={status:'saved',complete:true,entries:3},harAnswer={status:200,body:{log:{entries:[{}],_reb:{complete:true}}}};
  const document={querySelector:key=>({'#captured-export-dialog':dialog,'#captured-export-title':title,'#captured-export-context':context,'#open-captured-export':trigger})[key],createElement:()=>{const link=new Node();link.click=()=>{filenames.push(link.download);hrefs.push(link.href);};return link;},body:new Node(),documentElement:{classList:{contains:()=>native}},events:{},addEventListener(name,handler){this.events[name]=handler;}};
  const globals={TextEncoder,TextDecoder,Uint8Array,URLSearchParams,URL:class extends URL{static createObjectURL(blob){downloads.push(blob);return 'blob:authored';}static revokeObjectURL(){}},Blob,setTimeout:()=>0,document,navigator:{clipboard:{writeText:async text=>{if(clipboardError)throw Error('authored clipboard denial');clips.push(text);}}},
    webkit:{messageHandlers:{rebRequestExport:{postMessage:async payload=>{harSaves.push(payload);if(harWait)await harWait;return harResult;}}}},
    fetch:async (url,init)=>{fetches.push(url);const text=typeof harAnswer.body==='string'?harAnswer.body:JSON.stringify(harAnswer.body);return {ok:harAnswer.status===200,status:harAnswer.status,text:async()=>text};}};
  const api=runInNewContext(code+'\n;({installCapturedExportDialog})',globals);
  const workflow=api.installCapturedExportDialog({notice:message=>notices.push(message),
    getTrafficExport:id=>{trafficReads.push(id);return traffic&&JSON.parse(JSON.stringify(traffic));}});
  const set=(name,value)=>{fields[name].value=value;fields[name].events.change();};
  const open=()=>{if(dialog.open)workflow.close();trigger.click();assert(dialog.open);};
  return {fields,dialog,trigger,downloads,clips,notices,filenames,hrefs,harSaves,fetches,trafficReads,workflow,document,set,open,
    setClipboardError(value){clipboardError=value;},holdHar(promise){harWait=promise;},
    setTraffic(value){traffic=value;},setHarResult(value){harResult=value;},setHarAnswer(value){harAnswer=value;}};
}
const list={query:'sort=capture&order=desc&q=api',through:'41',matching:3,filtered:true};
// HTML dialog.close() queues its close event. A new opening can own the dialog
// before that event arrives; the old event must not erase its capture or file.
for(const native of [false,true]){
  const h=harness(native),f=h.fields,closed=[];
  h.dialog.close=()=>{h.dialog.open=false;closed.push(()=>h.dialog.events.close?.());};
  const flushClose=()=>{assert(closed.length>0);closed.splice(0).forEach(deliver=>deliver());h.workflow.sync();};
  const count=()=>h.downloads.length+h.clips.length;
  const bytes=new TextEncoder().encode(JSON.stringify(schema));
  h.setTraffic({selected:{id:'R7',label:'GET /x'},list});
  h.open();h.set('format','sdl');
  f.file.files=[{size:bytes.length,arrayBuffer:async()=>bytes.buffer}];await f.file.events.change();
  await f.submit.click();assert.equal(count(),1);
  h.open();assert.equal(f.format.value,'traffic_har');assert.equal(f.policy.value,'raw');
  flushClose();
  assert(h.dialog.open&&!f.submit.disabled,'A queued close cannot invalidate a reopened list');
  assert(f.format.options.every(option=>!option.disabled),'A reopened list keeps both formats');
  assert.equal(f.status.textContent,'');
  await f.submit.click();assert.equal(h.harSaves.length+h.hrefs.filter(href=>href.startsWith('/api/requests/har?')).length,1,'The reopened list still exports');

  h.open();h.set('format','sdl');
  let release;const file={size:bytes.length,arrayBuffer:()=>new Promise(resolve=>{release=resolve;})};
  f.file.files=[file];const reading=f.file.events.change();assert(f.submit.disabled);
  flushClose();assert.equal(f.file.files[0],file,'An old close cannot clear a new local file selection');
  release(bytes.buffer);await reading;assert(!f.submit.disabled,'An old close cannot cancel a new local file read');
  await f.submit.click();assert.equal(count(),2);

  if(native){
    h.open();let finish;h.holdHar(new Promise(resolve=>{finish=resolve;}));
    const saving=f.submit.click();assert(f.close.disabled&&f.cancel.disabled);
    flushClose();assert(f.close.disabled&&f.cancel.disabled&&f.submit.disabled,'An old close cannot release an active native save');
    h.workflow.close();assert(h.dialog.open,'Cannot claim cancellation after native handoff');assert.match(f.status.textContent,/Finish the active save/);
    finish();await saving;assert.match(f.status.textContent,/Saved 3 HAR entries locally/);
  }
  h.workflow.close();flushClose();assert(!h.dialog.open);assert.equal(f.file.files.length,0);
}
// Without a request index the dialog offers only local-file SDL: no choice of
// one, and an explicit reason. The file is read when chosen and written on Export.
for(const native of [false,true]){
  const h=harness(native),f=h.fields,count=()=>h.downloads.length+h.clips.length;
  h.open();assert.equal(count(),0);assert.equal(f.format.value,'sdl');assert.equal(f.destination.value,native?'copy':'save');
  assert(f['format-field'].hidden&&f['scope-field'].hidden&&f['policy-field'].hidden&&!f['file-field'].hidden,'A single possible mode is not presented as a choice');
  assert(f.format.options[0].hidden&&f.format.options[0].disabled,'Traffic HAR needs the request index');
  assert.equal(h.document.querySelector('#captured-export-title').textContent,'Export GraphQL schema');
  const context=h.document.querySelector('#captured-export-context').textContent;
  assert.match(context,/no request index to export from/);assert.doesNotMatch(context,/CDP|debugger/i);
  assert.match(f.note.textContent,/no introspection query is sent/);assert(f.file.focused);
  let previous=count(),reads=0;
  function selectFile(text,size){const bytes=new TextEncoder().encode(text);f.file.files=[{name:'../../ignored.graphql',size:size??bytes.length,arrayBuffer:async()=>{reads++;return bytes.buffer;}}];return f.file.events.change();}
  assert(f.submit.disabled);await selectFile(JSON.stringify(schema));assert.equal(count(),previous,'File choice prepares locally but never exports');assert.equal(reads,1);await f.submit.click();assert.equal(count(),++previous);assert.equal(reads,1);
  assert.match(native?h.clips.at(-1):await h.downloads.at(-1).text(),/type Query/);if(!native)assert.equal(h.filenames.at(-1),'schema.graphql');
  for(const invalid of ['{}','{"a":1,"a":2}','{"data":',JSON.stringify({...schema,errors:[{message:'partial'}]})]){await selectFile(invalid);await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/Local file failed/);}
  await selectFile('{}',1048577);assert(f.submit.disabled);await f.submit.click();assert.equal(count(),previous);assert.match(f.status.textContent,/1 MiB/);
  let release;f.file.files=[{size:2,arrayBuffer:()=>new Promise(done=>{release=done;})}];const pending=f.file.events.change();assert(f.submit.disabled);await f.submit.click();assert.equal(count(),previous);f.cancel.click();assert(!h.dialog.open);release(new TextEncoder().encode(JSON.stringify(schema)).buffer);await pending;assert.equal(count(),previous,'Cancel discards late file reads');assert(h.trigger.focused);
  h.trigger.focused=false;h.open();assert(f.submit.disabled,'Closing clears prepared schema');let prevented=false;h.dialog.events.cancel({preventDefault(){prevented=true;}});assert(prevented&&!h.dialog.open);assert(h.trigger.focused);
  h.open();await selectFile(JSON.stringify(schema));h.set('destination','copy');h.setClipboardError(true);await f.submit.click();assert.match(f.status.textContent,/authored clipboard denial/);assert.equal(count(),previous);h.setClipboardError(false);
  await f.submit.click();assert.equal(count(),++previous);assert.match(f.status.textContent,/Copied locally/);
  assert.equal(h.notices.length,0,'Export status stays in the dialog, not unrelated navigation');
}
// Traffic rows export as the backend's HAR: the exact selected row, or the list's
// query pinned to the index position it was read at. Raw asks for credential values.
for(const native of [false,true]){
  const h=harness(native),f=h.fields;
  h.setTraffic({selected:{id:'R7',label:'GET https://a.test/x'},list});h.open();
  assert.equal(f.format.value,'traffic_har');assert.equal(f.policy.value,'raw');assert.equal(f.scope.value,'list');assert.equal(f.destination.value,'save');
  assert(!f['format-field'].hidden&&!f['scope-field'].hidden&&!f['policy-field'].hidden);
  assert.equal(h.document.querySelector('#captured-export-title').textContent,'Export Traffic');
  assert.equal(h.document.querySelector('#captured-export-context').textContent,'Selected: GET https://a.test/x');
  assert.equal(f.scope.querySelector('[value="list"]').textContent,'Filtered list · 3 requests');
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
  h.setHarAnswer({status:200,body:{log:{entries:[{}],_reb:{complete:false,error:null,incomplete_entries:0,index:{malformed_records:'1'}}}}});await f.submit.click();assert.match(f.status.textContent,/Copied locally\. The request index .*could not read some of its records, so requests may be missing/);
  h.setHarAnswer({status:404,body:{error:'No request row has ID R7'}});await f.submit.click();assert.equal(h.clips.length,copies+2);assert.match(f.status.textContent,/No request row has ID R7/);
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
for(const token of ['data-export-format','data-export-scope','data-export-policy','data-export-file','captured_export_formats.js','traffic_copy.js'])assert(html.includes(token));
// Only what the app can export is offered: client projects and one capture's HAR are offline commands.
const values=name=>[...html.match(new RegExp('<select data-export-'+name+'>(.*?)</select>'))[1].matchAll(/value="([^"]+)"/g)].map(match=>match[1]);
assert.deepEqual(values('format'),['traffic_har','sdl']);
assert.deepEqual(values('policy'),['raw','credentials_withheld'],'Raw is the first and default data policy');
assert(!/Repeater|Client project/i.test(html),'No retired export or Repeater is named in the shipped page');
assert.match(html,/<button id="open-captured-export" type="button" aria-haspopup="dialog"/,'Traffic export uses the compact toolbar button, not inspector exchange-button height');
console.log('PASS compact export dialog: raw default, Traffic HAR of the selected row or the pinned list with credential values asked for or withheld, explicit formats and destinations, local file preparation without automatic output, schema/size bounds, cancel and focus return, native handoff and clipboard failure');
