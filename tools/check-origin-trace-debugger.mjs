import {checkSourceWindowModel} from './check-source-window.mjs';
import {canvasEvidenceFixture, checkCanvasFixture} from './check-canvas-ui.mjs';
import {checkConsoleDOM} from './check-console-workspace.mjs';
import {checkNativeConsoleLiveDocuments} from './check-native-console-live-documents.mjs';
import {checkFloat32Model} from './check-float32-ui.mjs';

import assert from "node:assert/strict";
import {checkCollectionController} from "./check-origin-trace-collection.mjs";
import {checkInvestigationCore} from "./check-investigation-navigation.mjs";
import {checkAnalystController} from './check-analyst-editor.mjs';
import {checkNotebookCore} from './check-investigation-notebook.mjs';
import {checkCommandPalette} from './check-command-palette.mjs';
import {checkSourceTreeModel} from "./check-source-tree-model.mjs";
import {root} from './origin-trace-debugger-check/harness.mjs';
await checkSourceWindowModel(root);
await checkSourceTreeModel(root);
await checkConsoleDOM(root);
await checkNativeConsoleLiveDocuments(root);
await checkCollectionController(root);
await checkInvestigationCore(root);
await checkCommandPalette(root);
await checkNotebookCore(root);
await checkAnalystController(root);
await checkFloat32Model(root);
await import('./origin-trace-debugger-check/app-shell.mjs');

const {packageGolden, packageGoldenBytes, packageInvalid, packageValid} = await import('./origin-trace-debugger-check/evidence-package.mjs');

await import('./origin-trace-debugger-check/console-wasm-models.mjs');
await import('./origin-trace-debugger-check/package-panel.mjs');

const {comparisonChangedInput, comparisonChangedResult, comparisonResult, comparisonUI} = await import('./origin-trace-debugger-check/traffic-table-comparison.mjs');

await import('./origin-trace-debugger-check/traffic-requests.mjs');

const {canvasProductionRules} = await import('./origin-trace-debugger-check/sources-ownership.mjs');
await import('./origin-trace-debugger-check/sources-derived-history.mjs');
const {canvasArtifact, canvasPngChunk, canvasPngFixture, canvasPngUrl} = await import('./origin-trace-debugger-check/canvas-ownership.mjs');

const {sourcesFixtureModels} = await import('./origin-trace-debugger-check/sources-browser-fixture.mjs');

const {observationFixtureContext, observationSourceBytes} = await import('./origin-trace-debugger-check/evidence-workspace.mjs');

// The rendered fixture tests presentation and user actions. The separate real
// native-writer/HTTP probe establishes authoritative export and validation.
function evidenceBrowserFixture() {
  const fixture={mode:'valid',requests:[],pending:[],lastValidation:null,observationActive:false,derivedRequests:0};
  fixture.observation=observationFixtureContext();
  const bytes=packageGoldenBytes;
  fixture.events=packageGolden.records.events.map(row=>({...row,...row.key}));
  fixture.artifacts=packageGolden.records.artifacts.map(row=>({...row,...row.key}));
  fixture.handle=async(request,response)=>{
    const path=new URL(request.url,'http://127.0.0.1').pathname;
    if(path==='/api/deobfuscation') fixture.derivedRequests++;
    if(fixture.observationActive){
      const send=value=>{response.writeHead(200,{'Content-Type':'application/json','Cache-Control':'no-store'});response.end(JSON.stringify(value));};
      if(fixture.observationFrozen&&['/api/events','/api/artifacts'].includes(path)){response.writeHead(304);response.end();return true;}
      if(path==='/api/events'){send({count:fixture.observation.events.length,events:fixture.observation.events,capture_mode:'live',broker_connected:true,capture_controls_available:false});return true;}
      if(path==='/api/artifacts'){send({count:fixture.observation.artifacts.length,artifacts:fixture.observation.artifacts});return true;}
      if(path==='/api/artifacts/9/content'){
        const parameters=new URL(request.url,'http://127.0.0.1').searchParams,offset=Number(parameters.get('offset')||0),limit=Number(parameters.get('limit')||2097152);
        const bytes=observationSourceBytes.subarray(offset,offset+limit);
        response.writeHead(200,{'Content-Type':'application/octet-stream','X-Artifact-Total-Bytes':String(observationSourceBytes.length),'X-Artifact-Offset':String(offset),'X-Artifact-Truncated':String(offset+bytes.length<observationSourceBytes.length)});response.end(bytes);return true;
      }
    }
    if(!['/api/evidence/packages/export','/api/evidence/packages/validate','/api/evidence/packages/compare'].includes(path)) return false;
    let body=Buffer.alloc(0);
    for await(const chunk of request) {
      if(body.length+chunk.length>(path.endsWith('/compare')?8392704:4194304)){response.writeHead(413);response.end();return true;}
      body=Buffer.concat([body,chunk]);
    }
    fixture.requests.push({path,bytes:body.length});
    if(path.endsWith('/validate'))fixture.lastValidation=body;
    const mode=fixture.mode;
    if(mode==='pending_export'&&path.endsWith('/export')||mode==='pending_validate'&&path.endsWith('/validate')||mode==='pending_compare'&&path.endsWith('/compare')) await new Promise(resolve=>fixture.pending.push(resolve));
    if(response.destroyed)return true;
    const send=(status,value)=>{response.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'});response.end(value);};
    if(mode==='writer_busy'){send(409,'{"error":"Synthetic held writer lease"}');return true;}
    if(mode==='unavailable'){send(503,'{"error":"Synthetic unavailable guarded store"}');return true;}
    if(path.endsWith('/export')){send(200,bytes);return true;}
    if(path.endsWith('/compare')){
      let supplied;try{supplied=JSON.parse(body);}catch{send(400,'{}');return true;}
      if(mode==='invalid'||body.includes(Buffer.from('"protocol_version": 1, "protocol_version": 1'))){send(400,'{}');return true;}
      const value=supplied.right?.package_id===comparisonChangedResult.right_package_id?structuredClone(comparisonChangedResult):structuredClone(comparisonResult);
      if(mode==='comparison_inconsistent')value.counts.equal_declared_metadata++;
      if(mode==='comparison_wrong_id')value.right_package_id='reb-package-v1:sha256:'+'0'.repeat(64);
      send(200,JSON.stringify(value));return true;
    }
    const invalid=mode==='invalid'||body.includes(Buffer.from('"protocol_version": 1, "protocol_version": 1'));
    const value=mode==='unsupported'?{...packageInvalid,status:'unsupported'}:invalid?packageInvalid:packageValid;
    send(200,JSON.stringify(value));return true;
  };
  fixture.release=()=>{for(const resolve of fixture.pending.splice(0))resolve();};
  return fixture;
}
// Exercise raw request admission and fixture status transitions before launching
// Chrome so a broken synthetic service cannot silently masquerade as UI success.
const evidenceFixtureControl=evidenceBrowserFixture();
async function evidenceFixtureResponse(path,body,mode='valid') {
  evidenceFixtureControl.mode=mode;
  const response={destroyed:false,writeHead(status,headers){this.status=status;this.headers=headers;},end(value){this.body=value;}};
  assert(await evidenceFixtureControl.handle({url:path,async *[Symbol.asyncIterator](){yield body;}},response));return response;
}
assert.deepEqual((await evidenceFixtureResponse('/api/evidence/packages/export',Buffer.from('{}'))).body,packageGoldenBytes);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/validate',packageGoldenBytes)).body).status,'valid');
for(const [mode,status] of [['writer_busy',409],['unavailable',503]])assert.equal((await evidenceFixtureResponse('/api/evidence/packages/export',Buffer.from('{}'),mode)).status,status);
for(const status of ['invalid','unsupported'])assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/validate',packageGoldenBytes,status)).body).status,status);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/compare',Buffer.from('{}'))).body).comparison_id,comparisonResult.comparison_id);
assert.equal(JSON.parse((await evidenceFixtureResponse('/api/evidence/packages/compare',Buffer.from(JSON.stringify({right:{package_id:comparisonChangedResult.right_package_id}})))).body).counts.changed_declared_metadata,1);
assert(comparisonUI.validResult(comparisonChangedResult,0,packageGolden.package_id,JSON.parse(new TextDecoder().decode(comparisonChangedInput)).package_id),'Changed product fixture must pass the actual UI response contract');
console.log('PASS Evidence browser fixture raw bytes, valid/invalid/unsupported, comparison and guarded-export errors (not rendered QA)');


const canvasFixtureOptions={artifact:canvasArtifact,png:canvasPngFixture,pngUrl:canvasPngUrl,chunk:canvasPngChunk};
await checkCanvasFixture(await canvasEvidenceFixture(canvasFixtureOptions),sourcesFixtureModels,canvasProductionRules.inspectCanvasPng);

console.log('PASS retained native/offline UI models; no rendered browser QA performed');
