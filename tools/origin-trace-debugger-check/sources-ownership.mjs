// Sources ownership through production app.js functions: pending refresh
// owners, catalogs, previews, analysis identity, Find and the review DOM.
// Its cases print no line of their own: sources-derived-history.mjs prints
// one PASS line for them and its own cases. Exports the owned-source fixtures.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {evidenceModelsSource} from '../evidence-models-source.mjs';
import {appSection, appSource, root, sourceFactsUI, TrafficFixtureNode} from './harness.mjs';

// Adversarial Sources ownership tests run production functions, not a second
// controller. Transport/DOM fixtures are inert and are not rendered acceptance.
function sourceProductionFunction(name) {
  const start = appSource.search(new RegExp(`^      (?:async )?function ${name}\\(`, 'm'));
  assert(start >= 0, name);
  const end = /^      }$/m.exec(appSource.slice(start));
  assert(end, name);
  return appSource.slice(start, start + end.index + end[0].length);
}
const ownershipFunctionNames = ['sourceIdentity', 'isSourceArtifact', 'sourceIsCurrent', 'sourceReference', 'sourceLimitText',
  'retireSourceAnalysis', 'releaseSourcePreview', 'canvasGalleryVisible', 'releaseCanvasPreview', 'retireCanvasPreviews', 'syncCanvasPreviews', 'pumpCanvasPreviews', 'retryCanvasPreview', 'stopCanvasPreview', 'canvasPreviewProgress', 'showCanvasGalleryPage', 'boundSourcePreviews', 'boundSourceAnalysis',
  'capturedSources', 'selectedSource', 'deobfuscationKey', 'validateSourceAnalysis', 'loadDeobfuscation',
  'sourceDisplayView', 'sourceHexView', 'sourceViewLabel', 'sourceDerivedView', 'loadArtifactContent', 'renderSourceLoading', 'cancelSourcePreview', 'refreshArtifacts', 'applyDocumentSearch', 'sourceFindFor', 'markSourceMatch',
  'closeSource',
  'sourceDisplayName', 'sourceKindLabel', 'sourceIcon', 'renderSourceWindowControls', 'revealSourceColumn', 'revealSourceBounds', 'sourceViewOfShownLine', 'setSourceGutterStop', 'sourceTextPoint', 'sourceReadingPoint', 'sourceReadingPlace', 'sourceDerivedSegments', 'sourcePlaceToKeep', 'showSourcePlace', 'moveSourceWindow', 'revealPagedLine', 'renderWasmInspectionPending', 'syncSourceDisplayControls', 'syncSourceDigest', 'sourceRewritten', 'sourceFindElsewhere', 'renderSourceTabs', 'retrySourcePreview', 'renderSourceContent', 'renderSourceLanguage', 'recolorSourceWindow',
  'sourceArtifactIdentityMatches', 'selectArtifact', 'sourceRepresentation', 'sourceWantedLine', 'sourceOriginalHighlighter', 'sourceFormattedView', 'sourceFormatWanted', 'sourcePositionText', 'syncFloat32Panel', 'textElement', 'deobfuscationRow', 'deobfuscationOwner', 'cancelDeobfuscation', 'retryDeobfuscation', 'retireDeobfuscationReveal',
  'discardStaticCleanup', 'toggleStaticCleanupComparison', 'updateDeobfuscationView', 'setDeobfuscationDisclosure', 'revealDeobfuscationChange', 'deobfuscationButton', 'deobfuscationDisclosure', 'renderDeobfuscationReport'];
const canvasProductionRules=runInNewContext(
  appSection('      const nativeCanvasCaptureDisplayLimit =','      const nativeCanvasDrawingMethods')+
  appSection('      const canvasDataUrlPattern =','      function canvasReadbackName(')+
  ';({nativeCanvasCaptureDisplayLimit,canvasPreviewReadLimit,canvasDataUrlPattern,canvasPreviewAxisLimit,canvasPreviewPixelLimit,canvasGalleryPixelLimit,inspectCanvasPng})', {atob});
const ownershipModels = evidenceModelsSource(root);
// The shipped paged Inspect client, wired as app.js wires it. A fresh client
// stands for one that released a module's pages.
const ownershipWasmInspection = await readFile(join(root, 'apps/research-ui/wasm_inspection.js'), 'utf8') + `
function newWasmInspection() {
  return createWasmInspectionClient({onChange: source => { if (state.sourceWasm && sourceIdentity(selectedSource()) === sourceIdentity(source)) renderSources(); }});
}
var wasmInspection = newWasmInspection();
`;
const ownershipSyntax = (await Promise.all(['source_syntax.js', 'source_syntax_mapping.js', 'source_syntax_pretty.js', 'source_syntax_tokens.js', 'source_syntax_highlight.js']
  .map(name => readFile(join(root, 'apps/research-ui', name), 'utf8')))).join('\n');
const ownershipProvenanceSite = '';
const ownershipHash = async text => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',
  typeof text === 'string' ? new TextEncoder().encode(text) : text)), byte => byte.toString(16).padStart(2, '0')).join('');
const ownedArtifact = async (id, text = 'const a = 1;', session = '1') => ({protocol_version:1, artifact_id:id, session_id:session,
  navigation_id:'1', frame_id:'1', parent_artifact_id:'0', creator_event_id:'0', kind:'javascript',
  url:`https://fixture.invalid/${id}.js`, mime_type:'text/javascript', byte_size:Buffer.byteLength(text), sha256:await ownershipHash(text), sensitive:false});
const ownedPayload = (source, text) => ({schema:'deobfuscation-analysis-v1', engine:'rust-oxc', mode:'derived', source_truncated:false,
  artifact_id:source.source_type === 'script' ? null : source.artifact_id,
  script_id:source.source_type === 'script' ? source.script_id : null, original_source:text,
  analysis:{source:{sha256:source.sha256 ?? source.hash,byte_size:Buffer.byteLength(text)},assumptions:[]},
  representation:{text,offset_unit:'utf-8-byte',segments:text ? [{kind:'verbatim',original_start:0,original_end:Buffer.byteLength(text),derived_start:0,derived_end:Buffer.byteLength(text)}] : []}});
function ownedContext(patch = {}) {
  const state = {artifacts:[], openArtifactIds:[], selectedArtifactId:null, deobfuscationRequests:new Map(), deobfuscationCache:new Map(),
    sourceFormatCache:new Map(),
    sourceDeobfuscated:false, sourceFormatted:false, sourceWasm:false, sessionMode:'live', ...patch.state};
  const sandbox = {console, state, TextEncoder, TextDecoder, Uint8Array, crypto, AbortController, setTimeout, clearTimeout, setInterval, clearInterval,
    sourceFactsFields:sourceFactsUI.sourceFactsFields, sourceFactsIdentity:sourceFactsUI.sourceFactsIdentity, sourceFactsUnavailable:sourceFactsUI.sourceFactsUnavailable, sourceFactsReadBytes:sourceFactsUI.sourceFactsReadBytes, sourceLoneSurrogates:sourceFactsUI.sourceLoneSurrogates, sourceLoneSurrogateNote:sourceFactsUI.sourceLoneSurrogateNote,
    appendSourceSyntax:(node,tokens)=>{node.textContent=tokens.map(value=>value.text).join('');}, sourceOccurrenceRange:()=>null,
    sourceFactsPanel:{original:()=>undefined,cancel(){}}, investigationBeforeSelection(){}, investigationPassiveSource:false, location:{protocol:'http:'}, document:{querySelector:()=>({hidden:true})},
    renderSources(){}, renderSourceHealth(){}, renderShellStatus(){}, renderFingerprintActivity(){}, applySourceSearch(){},
    elements:{signalRenderList:new TrafficFixtureNode()}, ...canvasProductionRules,
    sourceName:source=>source.url, sourceTreeFileIcon:()=>'file', evidencePackagePanel:{sync(){}}, evidenceWorkspace:{sync(){}},
    ...patch, state};
  const functions = [...(patch.productionFunctions ?? ownershipFunctionNames), ...(patch.functions ?? [])];
  return {state, sandbox, api:runInNewContext(ownershipModels + ownershipWasmInspection + ownershipSyntax + ownershipProvenanceSite + functions.map(sourceProductionFunction).join('\n') +
    (patch.productionSource ?? '') + `;({${functions.join(',')},${(patch.productionExports ?? []).join(',')}})`, sandbox)};
}
const sourceOwnershipReceipt = [];
const ownedDeferred = () => {let resolve; const promise = new Promise(done=>{resolve=done;}); return {promise,resolve};};
{
  const artifact=await ownedArtifact('1'), added=await ownedArtifact('2'), held=ownedDeferred(); let reads=0;
  const {state,api}=ownedContext({state:{artifacts:[artifact],openArtifactIds:['1'],selectedArtifactId:'1'},
    fetch:async url=>url.startsWith('/api/artifacts?') ? Response.json({count:2,artifacts:[{...artifact,loading:undefined},added]}) : (reads++,held.promise)});
  const pending=api.loadArtifactContent(artifact); assert(artifact.loading);
  await api.refreshArtifacts(); assert.equal(state.artifacts[0],artifact,'Refresh must preserve its pending owner');
  held.resolve(new Response('const a = 1;')); await pending;
  assert.equal(state.artifacts[0].content,'const a = 1;'); assert.equal(artifact.loading,false); assert.equal(reads,1);
  sourceOwnershipReceipt.push({test:'pending_refresh_owner',status:'passed',contentReads:reads});
}
{
  // A request body first in the catalog is not a source. Refresh selects the
  // first source instead, and no Sources path reads the body's bytes.
  const text='{"answers":"secret"}', script=await ownedArtifact('2');
  const body={...await ownedArtifact('1',text),kind:'request_body',capture_origin:'network_request',execution_context_id:'0',
    creator_event_id:'14',url:'https://api.example/getcaptcha?s=1',mime_type:'application/json',sensitive:true};
  const reads=[];
  const {state,api}=ownedContext({fetch:async url=>{
    if(url.startsWith('/api/artifacts?')) return Response.json({count:2,artifacts:[body,script]});
    reads.push(url); return new Response('const a = 1;');
  }});
  await api.refreshArtifacts();
  for(let i=0;i<50 && state.artifacts[1].loading;i++) await new Promise(resolve=>setTimeout(resolve,1));
  assert.equal(state.selectedArtifactId,'2'); assert.deepEqual([...state.openArtifactIds],['2']);
  assert.deepEqual([...api.capturedSources().map(source=>source.artifact_id)],['2']);
  assert.equal(api.selectArtifact('1'),false); assert.equal(state.selectedArtifactId,'2');
  assert.match(state.sourceNotice,/Request bodies are shown with their request in Traffic/);
  await api.loadArtifactContent(state.artifacts[0]); assert.equal(state.artifacts[0].content,undefined);
  assert.deepEqual(reads.filter(url=>url.includes('/api/artifacts/1/')),[],'Sources never reads a request body');
  sourceOwnershipReceipt.push({test:'request_body_is_not_a_source',status:'passed'});
}
{
  const old=await ownedArtifact('1'), newer=await ownedArtifact('1','const newer = 2;','2');
  const held=ownedDeferred(); let signal, reads=0;
  const {state,api}=ownedContext({state:{artifacts:[old],openArtifactIds:['1'],selectedArtifactId:'1'}, fetch:async (url,options)=>{
    if(url.startsWith('/api/artifacts?')) return Response.json({count:1,artifacts:[newer]});
    reads++; if(reads===1){signal=options.signal;return held.promise;} return new Response('const newer = 2;');
  }});
  const pending=api.loadArtifactContent(old); await api.refreshArtifacts(); assert(signal.aborted);
  held.resolve(new Response('const a = 1;')); await pending;
  await new Promise(resolve=>setImmediate(resolve));
  // The newly selected owner may still be in WebCrypto; await only that owner.
  for(let i=0;i<50 && state.artifacts[0].loading;i++) await new Promise(resolve=>setTimeout(resolve,1));
  assert.equal(state.artifacts[0].session_id,'2'); assert.equal(state.artifacts[0].content,'const newer = 2;');
  assert.equal(old.content,undefined); assert.equal(reads,2);
  sourceOwnershipReceipt.push({test:'session_reuse_retires_late_preview',status:'passed'});
}
{
  // The catalog is the whole manifest, read forward in 5,000-record pages
  // like get_artifacts: a one-record probe carries the ETag, growth is read
  // from the last boundary and any other change from the start. The first
  // 50,000 records are every kind; later ones only the kinds Sources needs.
  const template=await ownedArtifact('1');
  const records=(count,from=1,url='p')=>Array.from({length:count},(_,i)=>({...template,artifact_id:String(from+i),url:`https://fixture.invalid/${url}/${from+i}.js`}));
  const noise=(count,from)=>Array.from({length:count},(_,i)=>({...template,artifact_id:String(from+i),kind:'request_headers',capture_origin:'network_request',execution_context_id:'0',creator_event_id:'1',sensitive:true,url:`https://fixture.invalid/r/${from+i}`}));
  let manifest=records(12001);const lists=[];
  const {state,api}=ownedContext({fetch:async(url,options)=>{
    if(!url.startsWith('/api/artifacts?'))return new Response('const a = 1;');
    lists.push(url);const query=new URL(url,'http://fixture.invalid').searchParams,after=Number(query.get('after')),limit=Number(query.get('limit'));
    const etag=`"${manifest.length}:${manifest[0]?.artifact_id}:${url}"`;
    if(options.headers['If-None-Match']===etag)return new Response(null,{status:304});
    if(after>manifest.length)return Response.json({error:'The cursor is not a record boundary'},{status:400});
    const kinds=query.get('kind')?.split(','),page=[];let at=after;
    while(at<manifest.length&&page.length<limit){const record=manifest[at++];if(!kinds||kinds.includes(record.kind))page.push(record);}
    const next=String(at);
    return Response.json({count:page.length,artifacts:page,artifact_receiver_configured:true,artifact_receiver_connected:true,
      query:{direction:'forward',limit,returned:page.length,store_end:String(manifest.length),next_after:next,next_before:null,
        limited:page.length===limit,budget_exhausted:false,filters:{},scope:'all',scan_start:String(after),scan_end:next}},{headers:{ETag:etag}});
  }});
  await api.refreshArtifacts();
  assert.equal(state.artifacts.length,12001,'Every retained record is loaded, not the newest 500');
  assert.deepEqual(lists,['/api/artifacts?after=0&limit=1','/api/artifacts?after=0&limit=5000','/api/artifacts?after=5000&limit=5000','/api/artifacts?after=10000&limit=5000']);
  assert.equal(state.artifactCatalogLimit,0);
  const catalog=state.artifacts,first=catalog[0];lists.length=0;
  await api.refreshArtifacts();assert.deepEqual(lists,['/api/artifacts?after=0&limit=1']);assert.equal(state.artifacts,catalog,'An unchanged manifest is one 304 probe');
  manifest=[...manifest,...records(2,12002)];lists.length=0;await api.refreshArtifacts();
  assert.deepEqual(lists,['/api/artifacts?after=0&limit=1','/api/artifacts?after=12001&limit=5000'],'Growth is read from the last boundary');
  assert.equal(state.artifacts.length,12003);assert.equal(state.artifacts[0],first,'Appending keeps retained owners');
  manifest=records(3,90000,'replaced');lists.length=0;await api.refreshArtifacts();
  assert.deepEqual(lists,['/api/artifacts?after=0&limit=1','/api/artifacts?after=0&limit=5000'],'A replaced manifest is read from the start');
  assert.deepEqual([...state.artifacts.map(value=>value.artifact_id)],['90000','90001','90002']);
  // Request records past the first 50,000 records never push a source out of the catalog.
  const pageKinds=/&kind=([a-z_,]+)$/;
  manifest=[...noise(30000,1000000),...records(20000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifacts.length,50000);assert.equal(state.artifactCatalogLimit,0,'Exactly 50,000 records is a whole catalog, not a capped one');
  manifest=[...noise(50000,1000000),...records(25000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifacts.length,75000);assert.equal(state.artifactCatalogLimit,0,'A source after 50,000 request records is still listed');
  assert.equal(state.artifacts[0].kind,'request_headers','The unfiltered prefix keeps what Traffic, Evidence and packages read');
  assert.equal(state.artifacts.at(-1).artifact_id,'25000','Manifest order is kept across the two reads');
  assert.equal(lists.at(-1).match(pageKinds)[1].split(',').sort().join(),'bytecode_buffer,canvas_data_url,javascript,response_body,source_map,wasm,wasm_guest_adapter');
  assert(!/request_|cookie_list|stack/.test(lists.at(-1)),'Past the prefix only the kinds this catalog alone supplies are read');
  manifest=[...manifest,...noise(4,2000000),...records(2,30000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifacts.length,75002);assert.equal(lists.length,2);assert.match(lists[1],pageKinds,'Growth past the prefix continues as a filtered read');
  manifest=[...records(49997),...noise(3,1000000),...records(100000,200000),...records(2,900000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifacts.filter(api.isSourceArtifact).length,100000);assert.equal(state.artifactCatalogLimit,100000,'Sources stop at a visible bound');
  manifest=[...records(49997),...noise(3,1000000),...records(50003,200000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifacts.filter(api.isSourceArtifact).length,100000);assert.equal(state.artifactCatalogLimit,0,'Exactly the bound is not reported as over it');
  manifest=[...manifest,...records(1,900000)];lists.length=0;await api.refreshArtifacts();
  assert.equal(state.artifactCatalogLimit,100000);assert.deepEqual(lists.length,2,'A full catalog reads one record past its boundary and keeps none');
  manifest=[];lists.length=0;await api.refreshArtifacts();assert.equal(state.artifacts.length,0,'An emptied live manifest clears the catalog');
  sourceOwnershipReceipt.push({test:'catalog_pages_whole_manifest',status:'passed',records:12003});
}
{
  // The bare native route honors only limit, keeps the newest records and sends no query or ETag.
  const template=await ownedArtifact('1');
  const manifest=Array.from({length:7},(_,i)=>({...template,artifact_id:String(i+1),url:`https://fixture.invalid/native/${i+1}.js`}));
  const lists=[];
  const {state,api}=ownedContext({fetch:async url=>{
    if(!url.startsWith('/api/artifacts?'))return new Response('const a = 1;');
    lists.push(url);const limit=Number(new URL(url,'http://fixture.invalid').searchParams.get('limit'));
    const page=manifest.slice(-Math.min(Math.max(limit,1),5000));
    return Response.json({count:page.length,artifacts:page});
  }});
  await api.refreshArtifacts();
  assert.deepEqual(lists,['/api/artifacts?after=0&limit=1','/api/artifacts?limit=5000'],'A one-record probe from a reader that does not page is never the catalog');
  assert.equal(state.artifacts.length,7);assert.equal(state.artifactCatalogLimit,0);
  manifest.length=0;for(let i=0;i<5000;i++)manifest.push({...template,artifact_id:String(i+1),url:`https://fixture.invalid/native/${i+1}.js`});
  await api.refreshArtifacts();
  assert.equal(state.artifacts.length,5000);assert.equal(state.artifactCatalogLimit,5000,'A full unpaged answer is reported as partial');
  sourceOwnershipReceipt.push({test:'catalog_reads_unpaged_native_reply',status:'passed',records:5000});
}
{
  // Compiled script text keeps a lone surrogate as its own three-byte sequence,
  // which is not valid UTF-8. The preview shows one U+FFFD for it and counts it,
  // verifies the stored bytes, and does not call the text lossy; other damage still does.
  const encode = text => new TextEncoder().encode(text);
  const stored = new Uint8Array([...encode("var s = '"), 0xED, 0xA0, 0x80, ...encode("';")]);
  const damaged = new Uint8Array([...encode("var s = '"), 0xFF, 0xED, 0xB0, 0x80, ...encode("';")]);
  for (const [bytes, lossy, lone, shown] of [[stored, false, 1, "var s = '\uFFFD';"], [damaged, true, 1, "var s = '\uFFFD\uFFFD';"]]) {
    const artifact = {...await ownedArtifact('1'), byte_size: bytes.length, sha256: await ownershipHash(bytes)};
    const {api} = ownedContext({state: {artifacts: [artifact], selectedArtifactId: '1'}, fetch: async () => new Response(bytes)});
    await api.loadArtifactContent(artifact);
    assert(!artifact.loadError, artifact.loadError);
    assert.equal(artifact.content, shown);
    assert.equal(artifact.sourceTextLength, shown.length, 'one UTF-16 unit for each surrogate');
    assert.equal([artifact.contentLossy, artifact.contentLoneSurrogates, artifact.contentVerified].join(), [lossy, lone, true].join());
  }
  sourceOwnershipReceipt.push({test: 'lone_surrogate_preview_shows_replacement_and_counts_it', status: 'passed'});
}
{
  const artifact=await ownedArtifact('1'); let reads=0, bytes='const b = 1;';
  const {state,api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},fetch:async()=>{reads++;return new Response(bytes);}});
  await api.loadArtifactContent(artifact); assert.match(artifact.loadError,/SHA-256/); assert.equal(artifact.content,undefined);
  await api.loadArtifactContent(artifact); assert.equal(reads,1,'No implicit retry');
  bytes='const a = 1;'; await api.loadArtifactContent(artifact,{retry:true}); assert.equal(artifact.content,bytes);
  api.closeSource({...artifact,source_type:'artifact'}); assert.equal(artifact.content,undefined);
  assert.equal(artifact.sha256,await ownershipHash(bytes)); assert.equal(state.artifacts.length,1);
  sourceOwnershipReceipt.push({test:'wrong_preview_hash_explicit_retry_preserves_descriptor',status:'passed'});
}
{
  const original='\ufeffconst 雪 = "😀";\r\n雪;'; const artifact=await ownedArtifact('1',original); artifact.content=original;
  let payload=ownedPayload(artifact,original);
  const {state,api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},fetch:async()=>Response.json(payload)});
  await api.loadDeobfuscation(api.selectedSource()); const key=api.deobfuscationKey(api.selectedSource());
  assert.equal(state.deobfuscationRequests.get(key).status,'ready'); const successful=state.deobfuscationCache.get(key);
  const malformed = [value=>{value.artifact_id='999';}, value=>{value.analysis.source.sha256='b'.repeat(64);},
    value=>{value.original_source=original.replace('const','throw');}, value=>{value.analysis.source.byte_size++;},
    value=>{value.mode='analysis';}, value=>{value.source_truncated=true;}, value=>{value.analysis.assumptions=['standard-intrinsics'];},
    value=>{value.representation.segments[0].original_start=1;}, value=>{value.representation.segments=[];},
    value=>{value.representation.text='other';}, value=>{value.analysis.omissions={};},
    value=>{value.analysis.classification={evidence:[null]};},value=>{value.analysis.string_tables=[null];}];
  for(const corrupt of malformed) {
    payload=structuredClone(successful);corrupt(payload); await api.loadDeobfuscation(api.selectedSource(),{retry:true});
    assert.equal(state.deobfuscationRequests.get(key).status,'error'); assert.equal(state.deobfuscationCache.get(key),successful);
    assert.equal(api.sourceDisplayView(api.selectedSource()).content,original); assert.match(api.sourceViewLabel(api.selectedSource()),/Original evidence preview/);
  }
  // Even a forged cache cannot replace the original-mode preview.
  state.deobfuscationCache.set(key,{...successful,original_source:'forged evidence'});
  assert.equal(api.sourceDisplayView(api.selectedSource()).content,original);
  sourceOwnershipReceipt.push({test:'deob_identity_hash_assumptions_map_original_separation',status:'passed',rejections:malformed.length});
}
{
  const artifact=await ownedArtifact('1'); const held=ownedDeferred(); const {state,api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},fetch:async()=>held.promise});
  const pending=api.loadDeobfuscation(api.selectedSource());
  state.artifacts=[{...artifact,session_id:'99'}];
  held.resolve(Response.json(ownedPayload(artifact,'const a = 1;'))); await pending;
  assert.equal(state.deobfuscationCache.size,0);
  sourceOwnershipReceipt.push({test:'late_analysis_new_session_same_id_hash_rejected',status:'passed'});
}
{
  const text='x'.repeat(2097152), artifacts=await Promise.all(Array.from({length:12},(_,index)=>ownedArtifact(String(index+1),text)));
  const {state,api}=ownedContext({state:{artifacts,openArtifactIds:artifacts.map(value=>value.artifact_id)},fetch:async()=>new Response(text)});
  for(const artifact of artifacts){state.selectedArtifactId=artifact.artifact_id;await api.loadArtifactContent(artifact);}
  const loaded=artifacts.filter(value=>value.content!==undefined), characters=loaded.reduce((sum,value)=>sum+value.content.length,0);
  assert(loaded.length<=8 && characters<=32*1024*1024); assert.equal(artifacts[0].content,undefined);
  state.selectedArtifactId='1';await api.loadArtifactContent(artifacts[0]);assert.equal(artifacts[0].content,text);
  // A module keeps its verified bytes, every one of them; Hex formats a page of rows at a time.
  const binary=new Uint8Array(24*1024*1024+5).map((_,index)=>index*7);const wasm={...await ownedArtifact('99'),kind:'wasm',mime_type:'application/wasm',byte_size:binary.length,sha256:await ownershipHash(binary)};
  const hexUrls=[],hex=ownedContext({state:{artifacts:[wasm],selectedArtifactId:'99'},fetch:async url=>{hexUrls.push(url);return new Response(binary);}});
  await hex.api.loadArtifactContent(wasm);
  assert.deepEqual(hexUrls,[`/api/artifacts/99/content?limit=${binary.length}`],'One verified request reads the whole module');
  assert.equal(wasm.contentVerified,true);assert.equal(wasm.contentTruncated,false);assert.equal(wasm.content,undefined);
  assert.equal(wasm.hexBytes.length,binary.length);assert.equal(wasm.hexBytes[binary.length-1],binary[binary.length-1]);
  hex.state.sourceWindow={identity:hex.api.sourceIdentity(wasm),representation:hex.api.sourceRepresentation(wasm),line:1572864,column:0};
  const lastPage=hex.api.sourceDisplayView(wasm);
  assert.deepEqual([lastPage.page.lineBase,lastPage.page.lineCount],[1572000,1572865]);
  const lastRow=binary.subarray(binary.length-5),printable=[...lastRow].map(byte=>byte>=32&&byte<127?String.fromCharCode(byte):'.').join('');
  assert.equal(lastPage.content.split('\n').at(-1),`${(binary.length-5).toString(16).padStart(8,'0')}  ${[...lastRow].map(byte=>byte.toString(16).padStart(2,'0')).join(' ').padEnd(47,' ')}  |${printable}|`);
  assert.equal(hex.api.sourceDisplayView(wasm).page,lastPage.page,'A render of the same rows reuses the page');
  assert.match(hex.api.sourceViewLabel(wasm),/Original evidence preview/);assert.equal(hex.api.sourceLimitText(wasm,lastPage),'');
  // Released with its bytes.
  hex.api.releaseSourcePreview(wasm);assert.equal(wasm.hexBytes,undefined);assert.equal(hex.state.sourceHexPage,null);
  sourceOwnershipReceipt.push({test:'preview_byte_budget_and_whole_paged_hex',status:'passed',retainedPreviews:loaded.length,retainedUTF16TextBytes:characters*2,hexRows:lastPage.page.lineCount});
}
{
  // A 12 MiB one-line bundle loads whole and verified in one request, then
  // opens pretty-printed. Past the former 16 MiB cap every byte loads too.
  const line='var a=1;'.repeat(12*1024*1024/8),big=await ownedArtifact('12',line),bytes=new TextEncoder().encode(line);
  const overText='a'.repeat(40*1024*1024+1),over=await ownedArtifact('17',overText),urls=[];
  const serve=(body,total)=>async url=>{urls.push(url);const offset=Number(/offset=(\d+)/.exec(url)?.[1]??0),limit=Number(/limit=(\d+)/.exec(url)?.[1]??2097152);
    return new Response(body.subarray(offset,offset+limit),{headers:{'X-Artifact-Total-Bytes':String(total)}});};
  const ctx=ownedContext({state:{artifacts:[big],selectedArtifactId:'12',sourceFormatChoices:new Map()},fetch:serve(bytes,bytes.length)});
  await ctx.api.loadArtifactContent(big);
  assert.equal(big.content,line);assert.equal(big.contentVerified,true);assert.equal(big.contentTruncated,false);assert.equal(big.contentLongLine,true);
  assert.deepEqual(urls,[`/api/artifacts/12/content?limit=${bytes.length}`]);
  assert.equal(big.loadedBytes,bytes.length);
  assert.equal(ctx.state.sourceFormatted,true,'A minified bundle opens pretty-printed');
  ctx.state.sourceFormatChoices.set(ctx.api.sourceIdentity(big),false);assert.equal(ctx.api.sourceFormatWanted(big),false,'The researcher choice is remembered for the artifact');
  const overCtx=ownedContext({state:{artifacts:[over],selectedArtifactId:'17'},fetch:serve(new TextEncoder().encode(overText),overText.length)});
  await overCtx.api.loadArtifactContent(over);
  assert.equal(over.loadError,null);assert.equal(over.contentTruncated,false);assert.equal(over.contentVerified,true);
  assert.equal(over.content,overText,'Every byte of a 40 MiB text is shown');
  sourceOwnershipReceipt.push({test:'whole_preview_in_one_verified_request',status:'passed',requests:urls.length});
}
{
  const artifact=await ownedArtifact('1');artifact.content='const a = 1;';let reads=0;
  const {state,api}=ownedContext({state:{artifacts:[artifact]},fetch:async()=>{reads++;return new Response('const a = 1;');}});
  const identity={type:'captured-artifact',session:artifact.session_id,artifact:'1',sha256:artifact.sha256,bytes:artifact.byte_size};
  for(const wrong of [{...identity,session:'2'},{...identity,sha256:'b'.repeat(64)},{...identity,bytes:1}]) {
    assert.equal(api.selectArtifact('1',null,{passive:true,identity:wrong}),false);assert.equal(state.selectedArtifactId,null);
  }
  assert.equal(api.selectArtifact('1',null,{passive:true,identity}),true);assert.equal(state.selectedArtifactId,'1');assert.equal(reads,0);
  state.artifacts.push({...artifact,session_id:'2'});assert.equal(api.selectArtifact('1',null,{identity}),false);
  assert.equal(api.selectedSource(),null);assert.equal(reads,0);
  sourceOwnershipReceipt.push({test:'exact_passive_artifact_entry_and_global_ambiguity',status:'passed'});
}
{
  const artifact=await ownedArtifact('1'), held=ownedDeferred(),timers=new Map();let sequence=0,reads=0,signal;
  const {api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},
    setTimeout(callback,delay){const id=++sequence;timers.set(id,{callback,delay});return id;},clearTimeout(id){timers.delete(id);},
    fetch:async(url,options)=>{reads++;signal=options.signal;return reads===1?held.promise:new Response('const a = 1;');}});
  // Reading has no deadline: Cancel stops it, and Retry reads again.
  const old=api.loadArtifactContent(artifact);assert.equal(timers.size,0,'No read deadline is armed');
  api.cancelSourcePreview(artifact);
  assert(signal.aborted);assert.equal(artifact.loading,false);assert.match(artifact.loadError,/Reading was cancelled/);
  await api.loadArtifactContent(artifact,{retry:true});assert.equal(artifact.content,'const a = 1;');
  held.resolve(new Response('old wrong content'));await old;assert.equal(artifact.content,'const a = 1;');assert.equal(timers.size,0);
  sourceOwnershipReceipt.push({test:'preview_cancel_late_headers_explicit_retry',status:'passed'});
}
{
  const artifact=await ownedArtifact('1');artifact.content='const a = 1;';
  const digest=ownedDeferred(),timers=new Map();let sequence=0,hashes=0;
  const realHash=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(artifact.content));
  const {state,api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},
    crypto:{subtle:{digest(){hashes++;return hashes===1?digest.promise:Promise.resolve(realHash);}}},
    setTimeout(callback,delay){const id=++sequence;timers.set(id,{callback,delay});return id;},clearTimeout(id){timers.delete(id);},
    fetch:async()=>Response.json(ownedPayload(artifact,'const a = 1;'))});
  const old=api.loadDeobfuscation(api.selectedSource());for(let i=0;i<50&&!hashes;i++)await new Promise(resolve=>setImmediate(resolve));assert.equal(hashes,1);
  // Static cleanup has no deadline: only Cancel or a newer request retires it.
  assert.equal(timers.size,0);
  const key=api.deobfuscationKey(api.selectedSource());api.cancelDeobfuscation(api.selectedSource(),state.deobfuscationRequests.get(key));
  assert.equal(state.deobfuscationRequests.get(key).status,'cancelled');assert.match(state.deobfuscationRequests.get(key).error,/backend work was stopped/);
  await api.loadDeobfuscation(api.selectedSource(),{retry:true});const newer=state.deobfuscationCache.get(key);assert(newer);
  digest.resolve(realHash);await old;assert.equal(state.deobfuscationCache.get(key),newer);assert.equal(timers.size,0);
  sourceOwnershipReceipt.push({test:'analysis_cancel_late_crypto_cannot_replace_retry',status:'passed'});
}
{
  const artifact=await ownedArtifact('1'); const {api}=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'1'},
    fetch:async()=>new Response(new Uint8Array(2097153))});
  await api.loadArtifactContent(artifact);assert.equal(artifact.content,undefined);assert.match(artifact.loadError,/byte limit/);
  sourceOwnershipReceipt.push({test:'preview_reader_rejects_oversized_body_before_decode',status:'passed'});
}
{
  const artifact=await ownedArtifact('1');const source={...artifact,source_type:'artifact',content:'retained preview',deobfuscation:{original_source:'retained analysis'},controller:new AbortController()};
  const {api}=ownedContext();const reference=api.sourceReference(source);
  assert.equal(api.sourceIdentity(reference),api.sourceIdentity(source));
  for(const field of ['content','deobfuscation','controller'])assert.equal(Object.hasOwn(reference,field),false);
  sourceOwnershipReceipt.push({test:'ui_source_references_do_not_retain_evicted_payloads',status:'passed'});
}
// Minimal DOM fixture checks identity-stable remount avoidance and actual tab
// handlers. Real keyboard, hit-testing and geometry remain the browser gate.
{
  let active=null, searches=0, renders=0;let api;
  class Node {
    constructor(tag='div'){this.tagName=tag;this.children=[];this.attributes={};this.listeners={};this.dataset={};this.scrollLeft=0;this.scrollTop=0;this.textContent='';this.hidden=false;this.classList={contains:()=>false,add(){},toggle(){}};}
    setAttribute(key,value){this.attributes[key]=value;}getAttribute(key){return this.attributes[key];}
    append(...nodes){this.children.push(...nodes);}replaceChildren(...nodes){this.children=nodes;renders++;}
    contains(node){return this===node || this.children.some(child=>child.contains?.(node));}
    addEventListener(key,callback){(this.listeners[key]??=[]).push(callback);}getBoundingClientRect(){return{left:0,right:500};}
    focus(){active=this;}querySelector(selector){return selector==='[aria-selected="true"]'?this.children.find(node=>node.attributes['aria-selected']==='true'):null;}
  }
  const artifact=await ownedArtifact('1','a\nb\nc'),second=await ownedArtifact('2','second');artifact.content='a\nb\nc';second.content='second';
  const elements=Object.fromEntries(['sourceLanguage','sourceCode','sourceCodeEmpty','sourceCodeWrap','sourceEditorTabs','sourceTree'].map(key=>[key,new Node()]));
  const doc={createElement:tag=>new Node(tag),querySelector:()=>({hidden:false}),get activeElement(){return active;}};
  const context=ownedContext({state:{artifacts:[artifact,second],openArtifactIds:['1','2'],selectedArtifactId:'1'},elements,document:doc,
    renderSources(){api?.renderSourceTabs();},updateSourceDecorations(){},appendSourceSyntax(node,tokens){node.textContent=tokens.map(value=>value.text).join('');},
    applySourceSearch(){searches++;},fetch:async()=>new Response('a\nb\nc')});api=context.api;
  const source=api.selectedSource();api.renderSourceContent(source,{content:source.content,lineMap:null});const row=elements.sourceCode.children[0];
  elements.sourceCodeWrap.scrollTop=713;elements.sourceCodeWrap.scrollLeft=143;context.state.sourceSearchIndex=3;const oldRenders=renders,oldSearches=searches;
  api.renderSourceContent(api.selectedSource(),{content:source.content,lineMap:null});assert.equal(elements.sourceCode.children[0],row);
  assert.equal(elements.sourceCodeWrap.scrollTop,713);assert.equal(elements.sourceCodeWrap.scrollLeft,143);assert.equal(context.state.sourceSearchIndex,3);
  assert.equal(renders,oldRenders);assert.equal(searches,oldSearches);
  api.renderSourceTabs();elements.sourceEditorTabs.children[0].focus();
  const press=key=>active.listeners.keydown[0]({key,preventDefault(){}});
  press('ArrowRight');assert.equal(context.state.selectedArtifactId,'2');assert.equal(active.getAttribute('aria-selected'),'true');
  press('Home');assert.equal(context.state.selectedArtifactId,'1');press('End');assert.equal(context.state.selectedArtifactId,'2');
  press('Delete');assert.equal(context.state.openArtifactIds.length,1);assert.equal(context.state.selectedArtifactId,'1');assert.equal(second.content,undefined);
  sourceOwnershipReceipt.push({test:'same_view_scroll_find_dom_retained_keyboard_tabs',status:'passed',scrollTop:713,findOccurrence:3});
}
// Corrective integration regressions from independent review. These use the
// actual renderer, decoration updater, cursor receiver and Field trace pivot.
class SourceReviewNode {
  constructor(tag='div',doc){this.tagName=tag;this.doc=doc;this.children=[];this.attributes={};this.listeners={};this.dataset={};this.scrollLeft=0;this.scrollTop=0;this.hidden=false;this._text='';this.classes=new Set();this.classList={add:value=>this.classes.add(value),remove:value=>this.classes.delete(value),contains:value=>this.classes.has(value),toggle:(value,on)=>on?this.classes.add(value):this.classes.delete(value)};this.style={setProperty(){}};}
  set className(value){this.classes=new Set(value.split(' '));}get className(){return [...this.classes].join(' ');}
  get textContent(){return this._text+this.children.map(node=>node.textContent??'').join('');}set textContent(value){this._text=value;this.children=[];}
  setAttribute(key,value){this.attributes[key]=value;}getAttribute(key){return this.attributes[key];}
  append(...nodes){for(let node of nodes){if(typeof node==='string')node=this.doc.createTextNode(node);node.parent=this;this.children.push(node);}}replaceChildren(...nodes){this._text='';this.children=[];this.append(...nodes);}
  contains(node){return this===node||this.children.some(child=>child.contains?.(node));}addEventListener(key,callback){(this.listeners[key]??=[]).push(callback);}
  getBoundingClientRect(){return {left:0,right:500};}focus(){this.doc.activeElement=this;}scrollIntoView(){}
  matches(selector){const data=/^\[data-([a-z-]+)="([^"]*)"\]$/.exec(selector);if(data)return this.dataset[data[1].replace(/-([a-z])/g,(_,c)=>c.toUpperCase())]===data[2];if(selector==='[data-deob-control]')return this.dataset.deobControl!==undefined;if(selector==='[aria-selected="true"]')return this.attributes['aria-selected']==='true';if(selector==='.source-line[data-line]')return this.classes.has('source-line')&&this.dataset.line!==undefined;if(selector==='.source-line.current')return this.classes.has('source-line')&&this.classes.has('current');if(selector.startsWith('.'))return this.classes.has(selector.slice(1));return this.tagName===selector;}
  querySelectorAll(selector){return this.children.flatMap(node=>[...(node.matches?.(selector)?[node]:[]),...(node.querySelectorAll?.(selector)??[])]);}querySelector(selector){return this.querySelectorAll(selector)[0]??null;}closest(selector){return this.matches(selector)?this:this.parent?.closest(selector);}
}
function sourceReviewDOM() {
  const document={activeElement:null,querySelector:()=>({hidden:false})};
  document.createElement=tag=>new SourceReviewNode(tag,document);
  document.createTextNode=text=>{const node=new SourceReviewNode('text',document);node.textContent=text;return node;};
  const elements=Object.fromEntries(['sourceLanguage','sourceCode','sourceCodeEmpty','sourceCodeWrap','sourceEditorTabs','sourceTree','sourcePosition','sourceViewKind','sourceSize','sourceHash','sourceWasm','sourcePretty','sourceDeob','sourceHookPivot','deobfuscationReport','deobfuscationIntrinsics'].map(key=>[key,new SourceReviewNode('div',document)]));
  return {document,elements};
}
{
  // Every view shows the whole file, so none states a viewer limit beside the code.
  const over={...await ownedArtifact('17','x'),byte_size:16*1024*1024+1,content:'x'.repeat(16)};
  const {document:shownDocument,elements:shownElements}=sourceReviewDOM();
  shownElements.sourceLimitNotice=shownDocument.createElement('p');shownElements.sourceLimitNotice.hidden=true;
  const shown=ownedContext({state:{artifacts:[over],selectedArtifactId:'17'},document:shownDocument,elements:shownElements});
  const noticeFor=view=>{shown.api.syncSourceDisplayControls(over,view);return shownElements.sourceLimitNotice;};
  for(const view of [{},{formatted:{}},{formatPending:true},{wasm:{row:()=>null}},{derived:{}},{hex:{}}])assert.equal(noticeFor(view).hidden,true,'A whole file states no limit');
  assert.equal(shownElements.sourceViewKind.textContent,'Original','No view is labeled truncated');
  sourceOwnershipReceipt.push({test:'whole_files_state_no_viewer_limit',status:'passed'});
}
{
  const original='\ufeff'+Array.from({length:20001},(_,line)=>line===20000?'const lateNeedle="😀";':`// row ${line}`).join('\r\n');
  const artifact=await ownedArtifact('20001',original);Object.assign(artifact,{content:original,sourceTextLength:original.length});
  const {document,elements}=sourceReviewDOM();
  elements.sourceSearch=document.createElement('input');elements.sourceSearch.value='';elements.sourceSearchStatus=document.createElement('p');
  const ctx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'20001'},document,elements,sourceOccurrenceRange:()=>null,
    functions:['applySourceSearch','moveSourceCaretInMountedPage'],renderSources(){}});
  ctx.api.renderSourceContent(ctx.api.selectedSource());elements.sourceSearch.value='lateNeedle';ctx.api.applySourceSearch();
  assert.equal(ctx.state.sourceEditorView.window.line,20000);assert.match(elements.sourcePosition.textContent,/1 of 1 match · Line 20001, Column 7/);
  assert.equal(elements.sourceCode.querySelector('[data-local-line="20000"]').querySelector('.source-text').textContent,'const lateNeedle="😀";');
  assert(elements.sourceCode.children.length<=1000);
  elements.sourceSearch.value='no-match';ctx.api.applySourceSearch();assert.match(elements.sourcePosition.textContent,/complete retained text/);
  artifact.contentLossy=true;ctx.api.renderSourceContent(ctx.api.selectedSource());assert.match(elements.sourcePosition.textContent,/coverage is incomplete/);
  assert.match(elements.sourceSearchStatus.textContent,/Lossy/);
  artifact.contentLossy=false;artifact.content=original+'\n[Viewer preview limited to the first 2 MiB; original bytes are unchanged]';artifact.contentTruncated=true;
  ctx.api.renderSourceContent(ctx.api.selectedSource());elements.sourceSearch.value='Viewer preview';ctx.api.applySourceSearch();assert.match(elements.sourcePosition.textContent,/0 matches/);
  assert.equal(ctx.state.sourceEditorView.content,original,'Presentation notices never enter Find or mappings');
  elements.sourceSearch.value='';ctx.api.applySourceSearch();assert(!elements.sourcePosition.textContent.includes('matches'));
  ctx.api.moveSourceWindow(999,3);assert.equal(document.activeElement.dataset.localLine,'999');
  ctx.api.moveSourceWindow(1000,3);assert.equal(document.activeElement.dataset.localLine,'1000');
  // A match already mounted moves the caret and keeps the page; one on another page mounts that page.
  ctx.api.moveSourceWindow(999,3);const mountedRow=elements.sourceCode.children[0];
  elements.sourceSearch.value='row 12';ctx.api.applySourceSearch();
  assert.equal(elements.sourceCode.children[0],mountedRow,'Find keeps a page holding the match');
  assert.equal(ctx.state.sourceEditorView.window.line,12);assert.equal(ctx.state.sourceWindow.line,12);
  assert.deepEqual(elements.sourceCode.querySelectorAll('.current-line').map(row=>row.dataset.localLine),['12']);
  ctx.api.renderSourceContent(ctx.api.selectedSource());assert.equal(elements.sourceCode.children[0],mountedRow,'A later refresh keeps the moved caret and page');
  elements.sourceSearch.value='row 1000';ctx.api.applySourceSearch();
  assert.notEqual(elements.sourceCode.children[0],mountedRow,'A match on another page mounts it');assert.equal(ctx.state.sourceEditorView.window.start,1000);
  elements.sourceSearch.value='';ctx.api.applySourceSearch();
  ctx.state.selectedArtifactId='missing';elements.sourceSearch.value='lateNeedle';ctx.api.applySourceSearch();assert.match(elements.sourcePosition.textContent,/nothing searched/);
  sourceOwnershipReceipt.push({test:'retained_find_20001_line_coverage_notice_exclusion_stale_owner_and_window_boundaries',status:'passed'});
}
{
  // A match past a row's mounted columns still mounts the row around it.
  const original=`short\n${'x'.repeat(600)}needle`;
  const artifact=await ownedArtifact('20003',original);Object.assign(artifact,{content:original,sourceTextLength:original.length});
  const {document,elements}=sourceReviewDOM();
  elements.sourceSearch=document.createElement('input');elements.sourceSearch.value='';elements.sourceSearchStatus=document.createElement('p');
  const ctx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'20003'},document,elements,sourceOccurrenceRange:()=>null,
    functions:['applySourceSearch','moveSourceCaretInMountedPage'],renderSources(){}});
  ctx.api.renderSourceContent(ctx.api.selectedSource());const row=elements.sourceCode.children[0];
  elements.sourceSearch.value='needle';ctx.api.applySourceSearch();
  assert.notEqual(elements.sourceCode.children[0],row,'A cut column is not mounted, so the page renders');assert.equal(ctx.state.sourceEditorView.window.line,1);
  assert.equal(ctx.state.sourceEditorView.window.column,600);
  sourceOwnershipReceipt.push({test:'find_renders_only_when_the_match_is_not_mounted',status:'passed'});
}
{
  // A large Oxc layout is read one 1,000-line page at a time: absolute lines, the next page on request, Find in the evidence across pages.
  const unit='var a=[1,2],b=function(){return 3};',text=unit.repeat(899)+'var needle=[1,2],b=function(){return 3};';
  const laid=('var a = [1, 2],\n  b = function () {\n    return 3\n  };\n'.repeat(899)+'var needle = [1, 2],\n  b = function () {\n    return 3\n  };').split('\n');
  const anchors=[];
  for(let block=0;block*1000<laid.length;block++){const before=laid.slice(0,block*1000).join('').replace(/\s/g,'').length;let at=0;for(let seen=0;seen<before;at++)if(!/\s/.test(text[at]))seen++;while(/\s/.test(text[at]??''))at++;anchors.push(at);}
  const artifact={...await ownedArtifact('paged',text),source_type:'artifact',content:text};
  const {document,elements}=sourceReviewDOM();
  elements.sourceSearch=document.createElement('input');elements.sourceSearch.value='';elements.sourceSearchStatus=document.createElement('p');
  const loaded=new Set([0]),asked=[];let shown=0,ctx;
  const pageOf=block=>{const pageText=laid.slice(block*1000,block*1000+1000).join('\n'),base=anchors[block],input=text.slice(base,anchors[block+1]??text.length);
    return {paged:true,text:pageText,map:ctx.api.sourceWhitespaceMap(input,pageText),sourceInput:input,base,block,lineBase:block*1000,lineCount:laid.length,anchors,stride:1000,engine:'oxc',offset_unit:'utf-16-code-unit'};};
  const pages=new Map();
  const sourceFormatClient={page:(source,value,line)=>{const block=Math.min(anchors.length-1,Math.floor(line/1000));asked.push(block);
    if(!loaded.has(block))return {pending:true,previous:pages.get(shown)??null};shown=block;if(!pages.has(block))pages.set(block,pageOf(block));return pages.get(block);},forget(){}};
  ctx=ownedContext({state:{artifacts:[artifact],selectedArtifactId:'paged',sourceFormatted:true,sourceOriginalHighlighter:null,sourcePagedFind:null},document,elements,
    sourceOccurrenceRange:()=>null,sourceFormatClient,functions:['applySourceSearch','moveSourceCaretInMountedPage'],productionExports:['sourceWhitespaceMap'],renderSources(){}});
  ctx.api.renderSourceContent(ctx.api.selectedSource());
  const editor=()=>ctx.state.sourceEditorView;
  assert.equal(editor().index.lineCount,laid.length);assert.equal(elements.sourceCode.children.length,1000,'one page is mounted');
  assert.equal(elements.sourceCode.children[0].querySelector('.source-gutter').textContent,'1');
  assert(ctx.api.moveSourceWindow(2500,0),'a line on an unread page is accepted');
  assert.equal(editor().window.start,0,'the page shown last stays while the next is read');
  assert.equal(ctx.state.sourceWindow.line,2500);assert.match(elements.sourcePosition.textContent,/reading this part of the layout/);
  loaded.add(2);ctx.api.renderSourceContent(ctx.api.selectedSource());
  assert.deepEqual([editor().window.start,editor().window.line],[2000,2500]);
  const gutter=elements.sourceCode.children[0].querySelector('.source-gutter');
  assert.equal(gutter.textContent,'2001','the gutter numbers formatted lines of the whole layout');
  assert.match(gutter.title,/^Original 1:\d+ · show the original source$/);
  assert.equal(Number(gutter.title.match(/^Original 1:(\d+)/)[1])-1,anchors[2],'each row maps through its page anchor');
  elements.sourceSearch.value='needle';ctx.api.applySourceSearch();
  assert.match(elements.sourcePosition.textContent,/1 of 1 match · original 1:\d+ · reading its part of the layout/);
  assert.equal(ctx.state.sourceWindow.line,3000);loaded.add(3);
  ctx.api.renderSourceContent(ctx.api.selectedSource());
  assert.equal(editor().window.line,laid.length-4,'Find moves to the match once its page is read');
  assert.match(elements.sourcePosition.textContent,new RegExp(`1 of 1 match · Line ${laid.length-3}, Column 5`));
  // A move to other lines leaves the match behind: the position is the shown
  // line's, and nothing says its page is being read, because it is not.
  assert(ctx.api.moveSourceWindow(2100,0));ctx.api.applySourceSearch(false,0,{reveal:false});
  assert.match(elements.sourcePosition.textContent,/^Line 2101, Column 1 .*· 1 of 1 match, at original 1:\d+$/);
  // Next continues from the match Find is on, however far the view moved from it.
  elements.sourceSearch.value='function';ctx.api.applySourceSearch();loaded.add(1);
  for(const rank of [2,3])ctx.api.applySourceSearch(false,1);
  assert.match(elements.sourcePosition.textContent,/^3 of 900 matches · Line/);
  assert(ctx.api.moveSourceWindow(3100,0));ctx.api.applySourceSearch(false,1);assert.match(elements.sourcePosition.textContent,/^4 of 900 matches · Line/);
  sourceOwnershipReceipt.push({test:'paged_oxc_layout_absolute_lines_pending_page_find_across_pages',status:'passed'});
}
// Live script column selection retired with the CDP source transport.
{
  const original='const a=1; const b=2;',artifact=await ownedArtifact('map-complete',original);
  const {api}=ownedContext();
  for(const [text,segments] of [
    ['const b=2;',[{kind:'verbatim',original_start:11,original_end:21,derived_start:0,derived_end:10}]],
    ['const a=1;',[{kind:'verbatim',original_start:0,original_end:10,derived_start:0,derived_end:10}]],
    ['(3)',[{kind:'replacement',original_start:0,original_end:0,derived_start:0,derived_end:3}]],
  ]) {
    const payload=ownedPayload(artifact,original);payload.representation.text=text;payload.representation.segments=segments;
    await assert.rejects(api.validateSourceAnalysis(payload,{...artifact,source_type:'artifact'},false),/source map/);
  }
  sourceOwnershipReceipt.push({test:'deob_complete_original_map_no_implicit_deletion_or_zero_width_replacement',status:'passed'});
}

export {canvasProductionRules, ownedArtifact, ownedContext, ownedDeferred, ownedPayload, ownershipFunctionNames, ownershipHash, sourceOwnershipReceipt, sourceProductionFunction, sourceReviewDOM};
