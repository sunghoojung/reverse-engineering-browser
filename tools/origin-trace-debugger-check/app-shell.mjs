// Application shell checks: the fixture server's public-asset handler, the
// Sources Facts checks from check-source-facts-ui.mjs, and native entry-path
// wiring with the JavaScript consumer of the native=1 query.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {checkSourceFactsUI} from '../check-source-facts-ui.mjs';
import {readNativeAppSource} from '../native-app-sources.mjs';
import {root} from './harness.mjs';

// The fixture serves the same declared public leaves as the product. Inspect
// raw origin-form paths before URL normalization, so encoded/traversing paths
// cannot become an allowed asset accidentally.
const fixturePublicAssets = new Set(['index.html', ...[...(await readFile(join(root,'apps/research-ui/index.html'),'utf8')).matchAll(/(?:src|href)="([^"/]+\.(?:js|css))"/g)].map(match=>match[1])]);
function fixtureAssetName(raw) {
  const path=raw.split('?')[0],name=path==='/'?'index.html':path.startsWith('/')?path.slice(1):'';
  return /^[a-z][a-z0-9_]*\.(?:html|js|css)$/.test(name) && fixturePublicAssets.has(name) ? name : null;
}
async function serveFixtureAsset(request,response) {
  const name=fixtureAssetName(request.url);
  if (!name) {response.writeHead(404);response.end();return;}
  try {
    response.writeHead(200, {'Content-Type':name.endsWith('.js')?'text/javascript':name.endsWith('.css')?'text/css':'text/html'});
    response.end(await readFile(join(root,'apps/research-ui',name)));
  } catch {response.writeHead(404);response.end();}
}
for (const path of ['/float32_inspector.js','/float32_inspector.js?cache=1','/']) {
  let status,body;await serveFixtureAsset({url:path},{writeHead:value=>{status=value;},end:value=>{body=value;}});
  assert.equal(status,200);assert.deepEqual(body,await readFile(join(root,'apps/research-ui',fixtureAssetName(path))));
}
for (const path of ['/../float32_inspector.js','/x/../float32_inspector.js','/%66loat32_inspector.js','/%2e%2e/float32_inspector.js','/x%2ffloat32_inspector.js','//float32_inspector.js','/float32_inspector.js/','/analyst_runner_core.js','/missing.js','/float32_inspector.js#fragment']) {
  let status;await serveFixtureAsset({url:path},{writeHead:value=>{status=value;},end(){}});assert.equal(status,404,path);
}
console.log('PASS actual fixture public-asset handler: Float32 bytes, canonical paths, private/unknown/traversing/encoded negatives (not rendered QA)');
await checkSourceFactsUI(root);

// Native capabilities must not depend on callers remembering a URL flag.
// Execute the actual JS consumer; Swift normalization itself is tested by the
// compiled app during macOS app-build, not by a JS translation here.
const nativeStateMarker=(await readFile(join(root,'apps/research-ui/app_state.js'),'utf8')).split('\n')[0];
for(const [search,expected] of [['',false],['?x=a%2Bb&x=c%26d',false],['?native=1',true],['?native=0&native=2',true],['?%6Eative=1',true],['?Native=1',false]]){
  let native=false;runInNewContext(nativeStateMarker,{location:{search},URLSearchParams,document:{documentElement:{classList:{add(name){assert.equal(name,'native-shell');native=true;}}}}});assert.equal(native,expected);
}
const nativeAppSource=await readNativeAppSource(root);
assert.match(nativeAppSource,/return nativeUIURL\(arguments\[urlFlag \+ 1\]\)/);
// The app loads documents through one function; each caller passes a
// normalized live URL, the requested --ui-url or the bundled workspace. A
// stopped page reloads only through the same normalization.
assert.match(nativeAppSource,/return nativeUIURL\(published\.absoluteString\)/);
// The agent bridge and the live session panel trust the same explicitly
// loaded document as export.
assert.match(nativeAppSource,/private func load\(_ url: URL\) \{\s+closeGuard\?\.prepareForLoad\(url\)\s+clientProjectExport\?\.prepareForLoad\(url\)\s+agentBridge\?\.prepareForLoad\(url\)\s+sessionPanel\?\.prepareForLoad\(url\)\s+webView\?\.load\(URLRequest\(url: url\)\)/);
assert.match(nativeAppSource,/guard let self, self\.readyLiveWorkspaceURL == url else \{ return \}\s+self\.liveWorkspaceURL = url\s+self\.load\(url\)/);
assert.match(nativeAppSource,/load\(requestedUIURL \?\? localApplicationURL\)/);
assert.match(nativeAppSource,/self\.load\(localApplicationURL\)/);
assert.match(nativeAppSource,/\$0\.scheme == "reb" \? \$0 : nativeUIURL\(\$0\.absoluteString\)/);
assert.match(nativeAppSource,/self\.localApplicationURL = localApplicationURL/);
assert.match(nativeAppSource,/URL\(string: "reb:\/\/app\/index\.html\?native=1"\)/);
assert.equal((nativeAppSource.match(/webView\??\.load\(URLRequest\(url:/g)??[]).length,2,'Review every new native entry path');
// Open Session and Review Session reload only the bundled workspace, after
// pointing its stores at the recorded session folder.
assert.match(nativeAppSource,/contentHandler\.open\(stores, backendArguments: self\.storedBackendArguments\(stores\)\)\s+self\.load\(localApplicationURL\)/);
assert.equal((nativeAppSource.match(/\bload\((?:url|localApplicationURL|requestedUIURL \?\? localApplicationURL)\)/g)??[]).length,6,'Review every new native entry path');
assert.match(nativeAppSource,/components\.percentEncodedQuery = \(retained \+ \["native=1"\]\)\.joined/);
assert.match(nativeAppSource,/name\.removingPercentEncoding != "native"/);
assert.match(nativeAppSource,/contains\("--check-native-ui-url"\) \{\s+checkNativeUIURLs\(\)\s+return/);
assert.match(await readFile(join(root,'scripts/build-research-app.sh'),'utf8'),/"\$\{macos_path\}\/OriginTrace" --check-native-ui-url/);
console.log('PASS native entry-path wiring and actual JS query consumer (Swift helper execution requires macOS app-build)');
