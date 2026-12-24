import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {runInNewContext} from 'node:vm';
import {createRequire} from 'node:module';
import {evidenceModelsSource} from './evidence-models-source.mjs';
import {readResearchUiApp} from './research-ui-app.mjs';

const {parseHTML} = createRequire(new URL('ui-startup-deps/', import.meta.url))('linkedom');
const RebRequestTabs = createRequire(import.meta.url)('../apps/research-ui/request_tabs.js');

const source = (await Promise.all(['traffic_view.js', 'traffic_view_rows.js', 'traffic_view_coverage.js']
  .map(name => readFile(new URL('../apps/research-ui/' + name, import.meta.url), 'utf8')))).join('');
const plain = value => JSON.parse(JSON.stringify(value));
const body = (text = '', base64 = '') => ({state:'available', mime:'application/json', text, base64, truncated:false, reason:''});
const rawUrl = 'https://synthetic-user:synthetic-pass@example.test/path?token=synthetic-query#synthetic-fragment';
const request = () => ({id:'same-id', tabId:'same-tab', captureOwner:['synthetic-instance',1], captureDropped:7,
  captureLimits:{requests:1000, body_bytes:131072, headers:128, header_bytes:65536},
  captureRecord:{id:'same-id', target_title:'Synthetic title', url:rawUrl, document_url:rawUrl,
    started_monotonic_ms:1, wall_time_ms:2, url_truncated:false, document_url_truncated:false,
    initiator:{sites:[{source:rawUrl, function:'synthetic_function'}], gaps:[]},
    request:{headers:[['Authorization','Bearer synthetic-auth'],['Cookie','synthetic-cookie'],
      ['Proxy-Authorization','synthetic-proxy'],['X-Custom-Token','synthetic-custom']], headers_truncated:false, body:body()},
    response:{headers:[['Set-Cookie','synthetic-response-cookie']], headers_truncated:true, body:body()}}});
let selected = request();
const api = runInNewContext(source + ';({trafficCaptureDocument})', {URL, TextEncoder, TextDecoder});
for (const text of ['{"password":"synthetic-json","n":9007199254740993,"dup":1,"dup":2}',
  'token=synthetic-form&token=second+value', '\ufeff雪\r\n<script>synthetic-plain</script>']) {
  selected.captureRecord.request.body = body(text);
  selected.captureRecord.response.body = body('', Buffer.from([0,255,1,2,3]).toString('base64'));
  const original = JSON.stringify(selected);
  const raw = api.trafficCaptureDocument(selected);
  assert.equal(raw.mode, 'raw'); assert.equal(raw.format, 'reb-traffic-capture-v1');
  assert.deepEqual(plain(raw.record), selected.captureRecord);
  assert.deepEqual(Buffer.from(raw.record.request.body.text), Buffer.from(text));
  assert.equal(raw.record.response.body.base64, 'AP8BAgM=');
  const redacted = api.trafficCaptureDocument(selected, 'redacted_copy');
  assert.equal(redacted.record.url, 'https://example.test/path');
  assert.equal(redacted.record.document_url, 'https://example.test/path');
  assert.equal(redacted.record.initiator.sites[0].source, 'https://example.test/path');
  assert.equal(redacted.record.response.headers_truncated, true);
  assert.equal(redacted.record.request.body.state, 'redacted');
  assert.equal(redacted.record.request.body.text, ''); assert.equal(redacted.record.response.body.base64, '');
  for (const side of ['request','response']) assert(redacted.record[side].headers.every(([,value]) => value === '<redacted>'));
  assert.match(redacted.warning, /Paths, header names and other metadata may contain secrets/);
  assert.equal(JSON.stringify(selected), original, 'Redacted export must not alter original values or bytes');
  redacted.record.request.headers.push(['synthetic-new','synthetic']);
  assert.equal(JSON.stringify(selected), original, 'Export copy must not alias retained data');
}
assert.throws(() => api.trafficCaptureDocument(selected,'automatic'), /Unknown/);
assert.throws(() => api.trafficCaptureDocument(null), /saved capture record is required/);
for (const state of ['missing','loading','error','empty']) {
  selected.captureRecord.request.body = {...body(),state,truncated:true,reason:'Synthetic capture limitation'};
  const exported = api.trafficCaptureDocument(selected,'redacted_copy');
  assert.equal(exported.record.request.body.state,state);
  assert.equal(exported.record.request.body.truncated,true);
  assert.equal(api.trafficCaptureDocument(selected).record.request.body.reason,'Synthetic capture limitation');
}
console.log('PASS saved reb-traffic-capture-v1 export copy: synthetic credentials/URLs/JSON/form/plain/binary preservation, nonmutating explicit redaction, original-byte equality and limitation disclosure (offline exporter library; no live UI)');

// Native failed-request notices: the production notice, chips and models in
// a LinkeDOM document (no rendering or focus).
{
  const ui = name => readFile(new URL(`../apps/research-ui/${name}`, import.meta.url), 'utf8');
  const [app, chips] = await Promise.all([readResearchUiApp(), ui('evidence_chips.js')]);
  const models = evidenceModelsSource();
  const start=app.indexOf('      // A capture notice the researcher dismissed');
  const end=app.indexOf('      function textElement(',start);
  assert(start>=0 && end>start);
  const {window} = parseHTML('<!doctype html><html><body><div id="network-notice"></div><input id="filter"><button class="request-flag" data-flag="failed" aria-pressed="false">Failed</button></body></html>');
  const document = window.document;
  const state={sessionMode:'live',broker:'connected',connection:'connected',events:[{category:'network',type:'request_completed',error_code:0,session_id:'1',process_id:1,sequence_number:'1'}],requests:[],trafficFlags:{}};
  const networkNotice=document.getElementById('network-notice');
  const failedFlag=document.querySelector('.request-flag');
  failedFlag.addEventListener('click',()=>{state.trafficFlags={...state.trafficFlags,failed:!state.trafficFlags.failed};failedFlag.setAttribute('aria-pressed',String(state.trafficFlags.failed));});
  const assertQuiet=()=>{assert.equal(networkNotice.hidden,true);assert.equal(networkNotice.textContent,'');};
  const standingProse=/CDP capture|debugger is disconnected|Failed requests:/;
  const helperStart=source.indexOf('function trafficRequestFailed(');
  const helperEnd=source.indexOf('function renderTrafficRows(',helperStart);
  const context={state,TextEncoder,document,window,globalThis:null,navigator:{},setTimeout,clearTimeout,
    shownSequenceGaps:()=>0n,shownQueueDrops:()=>0n,shownNamedGaps:()=>[],eventCountScopeLabel:()=>'authored fixture',
    elements:{networkNotice,requestFilter:document.getElementById('filter')},showCaptureGapsInEvidence(){}};
  context.globalThis=context;
  runInNewContext(chips,context);
  const checks=runInNewContext(source.slice(helperStart,helperEnd)+'\n'+models+'\n'+app.slice(start,end)+';({renderNetworkNotice,trafficRequestFailed,trafficFailedRequestCount})',context);
  // Native rows from requestsFromEvents: request_failed sets failed and the Failed status label.
  const loadingFailed={id:'row-failed-1',path:'https://example.com/logo.png',method:'GET',status:'failed',failed:true,operation:'request_failed'};
  const nativeFailed={id:'row-failed-2',path:'https://example.com/asset',method:'GET',status:'failed',failed:true,operation:'request_failed'};
  const ok={id:'ok',path:'https://example.com/ok',method:'GET',status:200,failed:false,operation:'request_completed'};
  const httpError={id:'missing',path:'https://example.com/missing',method:'GET',status:404,failed:false,operation:'request_completed'};
  const interrupted={id:'interrupted',path:'https://example.com/redirect',method:'GET',status:'incomplete',failed:false,interrupted:true,operation:'request_failed'};
  assert.equal(checks.trafficRequestFailed(loadingFailed),true);
  assert.equal(checks.trafficRequestFailed(nativeFailed),true);
  assert.equal(checks.trafficRequestFailed(interrupted),false,'An observation handoff is not a failed request');
  assert.equal(checks.trafficRequestFailed(ok),false);
  assert.equal(checks.trafficRequestFailed(httpError),false,'An HTTP error status is not the Failed row');
  assert.equal(checks.trafficRequestFailed({error_code:0,status:200,failed:false,path:'https://example.com/quiet'}),false);
  assert.equal(checks.trafficRequestFailed({type:'gap',dropped_connections:4}),false);
  assert.equal(checks.trafficFailedRequestCount([ok,httpError]),0);
  assert.equal(checks.trafficFailedRequestCount([loadingFailed,nativeFailed,ok,httpError]),2);
  const eventsBefore=JSON.stringify(state.events);
  state.requests=[ok,loadingFailed];
  checks.renderNetworkNotice();
  const failedChip=()=>networkNotice.querySelector('.ev-chip[data-key="failed"]');
  assert.equal(networkNotice.dataset.kind,'empty','A failed HTTP row does not become a capture gap');
  assert.equal(networkNotice.hidden,false);
  assert.equal(failedChip().textContent,'1 failed');
  assert.equal(failedChip().getAttribute('aria-label'),'1 failed request: show only failed requests');
  assert.equal(failedChip().getAttribute('aria-pressed'),'false');
  assert.equal(networkNotice.querySelector('.ev-notice-lead').hidden,true,'Failed rows alone are not an incomplete capture');
  assert.equal(networkNotice.querySelector('.ev-notice-dismiss'),null,'Only a gap line can be dismissed');
  assert.doesNotMatch(networkNotice.textContent,/queue reports|Dropped:|sequence gap/);
  assert.doesNotMatch(networkNotice.textContent, standingProse);
  assert.equal(JSON.stringify(state.events),eventsBefore);
  assert.equal(state.events[0].error_code,0);
  // The chip is the Failed filter.
  failedChip().click();
  assert.equal(state.trafficFlags.failed,true);
  assert.equal(failedChip().getAttribute('aria-pressed'),'true','The chip shows the filter it applies');
  state.requests=[ok,loadingFailed,nativeFailed];
  checks.renderNetworkNotice();
  assert.equal(networkNotice.dataset.kind,'empty');
  assert.equal(failedChip().textContent,'2 failed');
  state.requests=[ok,httpError];
  checks.renderNetworkNotice();
  assertQuiet();
  console.log('PASS native failed-row notices without changing queue or error counters: one chip that is the Failed filter (LinkeDOM model)');
}

// Native scope buttons label tabs by a known domain, else its tab ID.
{
  const app = await readResearchUiApp();
  const first = app.indexOf('      function trafficLocalScopes()');
  const last = app.indexOf('      function trafficRequestFilterKey(', first);
  class ScopeNode {
    constructor() { this.children=[];this.dataset={}; }
    append(...nodes) { this.children.push(...nodes);for(const node of nodes)node.parent=this; }
    insertBefore(node,before) { this.children=this.children.filter(value=>value!==node);const index=this.children.indexOf(before);this.children.splice(index<0?this.children.length:index,0,node);node.parent=this; }
    remove() { this.parent.children=this.parent.children.filter(value=>value!==this); }
    get lastElementChild() { return this.children.at(-1); }
    setAttribute() {} addEventListener() {} contains() { return false; }
  }
  const state={requests:[{tabId:'worker-a',path:'fixture.test'}],requestTabId:'all',requestDomain:'all'};
  const elements={requestTabScopes:new ScopeNode(),requestDomain:new ScopeNode()};
  const scopes=runInNewContext(app.slice(first,last)+';({renderRequestScopes,trafficIndexScopes})',{
    state,elements,document:{activeElement:null,createElement:()=>new ScopeNode()},
    requestTabGroups:()=>[{id:'worker-a',requests:state.requests}],requestDomain:request=>request.path?.replace(/^https?:\/\//,'').split('/')[0],
    RebRequestTabs,...runInNewContext(source+';({trafficShortName, trafficTextOrder: typeof trafficTextOrder === "function" ? trafficTextOrder : undefined})')});
  const render=()=>scopes.renderRequestScopes();
  render();
  assert.equal(elements.requestTabScopes.children[0].children[0].textContent,'All tabs');
  assert.equal(elements.requestTabScopes.children[1].children[0].textContent,'fixture.test');
  assert.match(elements.requestTabScopes.children[1].title,/tab id worker-a/);
  for (const missing of [undefined, 'unknown']) {
    state.requests=[{tabId:'worker-a',path:missing}];
    render();
    assert.equal(elements.requestTabScopes.children[1].children[0].textContent,'Tab worker-a', String(missing));
  }
  // Until the index answers the page lists domains in its order, not in a language's.
  state.requests=['localhost:8080','a_b.test','a-b.test','localhost.test'].map(host=>({tabId:'worker-a',path:`http://${host}/`}));
  render();
  assert.deepEqual(elements.requestDomain.children.map(option=>option.textContent),
    ['All domains (4)','a-b.test (1)','a_b.test (1)','localhost.test (1)','localhost:8080 (1)']);
  // Request index facets count the whole session, not the retained window.
  scopes.renderRequestScopes(scopes.trafficIndexScopes({through:20000,facets:{tabs:[{tab_id:'7',count:19999,domains:['unknown','late.test']},
    {tab_id:'0',count:1,domains:['unknown']}],domains:[{domain:'late.test',count:19999},{domain:'unknown',count:1}]}}));
  assert.deepEqual(elements.requestTabScopes.children.map(button=>[button.children[0].textContent,button.children[1].textContent]),
    [['All tabs','20000'],['late.test','19999']]);
  assert.equal(scopes.trafficIndexScopes({through:20000,facets:{tabs:[{tab_id:'0',count:1,domains:[]}],domains:[]}}).unresolved,1,
    'a row without a tab is a footer capture error, not a tab');
  assert.deepEqual(elements.requestDomain.children.map(option=>option.textContent),['All domains (20000)','late.test (19999)','unknown (1)']);
  // Tabs on one host are told apart by their page, which the index names.
  const answer=scopes.trafficIndexScopes({through:9,facets:{tabs:[['7','http://a.test/shop/index.html'],['8','http://a.test/cart'],['9',null]].map(([tab_id,page])=>
    ({tab_id,count:3,domains:['a.test'],page})),domains:[]}});
  scopes.renderRequestScopes(answer);
  assert.deepEqual(elements.requestTabScopes.children.slice(1).map(button=>[button.children[0].textContent,button.dataset.menuLabel]),
    [['index.html','a.test/shop/index.html · tab 7'],['cart','a.test/cart · tab 8'],['9 · a.test','a.test · tab 9']]);
  assert.match(elements.requestTabScopes.children[1].title,/^a\.test\/shop\/index\.html · a\.test · tab id 7$/);
  console.log('PASS Traffic tab-scope labels use a known domain, else a Tab fallback, and tell tabs on one host apart by page in the chips and the overflow menu; index facets give session-wide counts and no-tab rows stay a footer error (production function; not rendered QA)');
}
