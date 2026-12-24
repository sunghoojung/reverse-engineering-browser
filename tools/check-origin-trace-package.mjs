import assert from 'node:assert/strict';
import {spawn, execFileSync} from 'node:child_process';
import {access, cp, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile} from 'node:fs/promises';
import {constants, readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {nativeAppSourceFiles, readNativeAppSource} from './native-app-sources.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));

// Check the existing explicit allowlists, not a second generated asset manifest.
export async function checkPackageContract() {
  const build = await readFile(join(root, 'scripts/build-research-app.sh'), 'utf8');
  const loops = [...build.matchAll(/for asset in ([^\n]+); do/g)];
  assert.equal(loops.length, 1, 'UI assets must have one packaging copy loop');
  const assets = loops[0][1].split(/\s+/);
  assert.equal(new Set(assets).size, assets.length);
  assert.match(build, /cp "\$\{repo_root\}\/apps\/research-ui\/\$\{asset\}" "\$\{research_ui_resources\}\/\$\{asset\}"/);
  assert.doesNotMatch(build, /"\$\{resources_path\}\/(?:\$\{asset\}|[^"/]+\.(?:js|css|html))"/);
  const html = await readFile(join(root, 'apps/research-ui/index.html'), 'utf8');
  const publicAssets = ['index.html', ...[...html.matchAll(/(?:src|href)="([^"/]+\.(?:js|css))"/g)].map(match => match[1])];
  assert.deepEqual([...assets].sort(), [...publicAssets, 'analyst_runner_core.js', 'analyst_runner_node.js'].sort());
  for (const asset of assets) {
    assert.match(asset, /^[a-z][a-z0-9_]*\.(?:html|css|js)$/);
    assert((await stat(join(root, 'apps/research-ui', asset))).size > 0);
  }
  const native = await readNativeAppSource(root);
  for (const name of nativeAppSourceFiles) assert(build.includes(`apps/research-ui/macos/${name}"`), `The app compiles ${name}`);
  // And the reverse: a file added to app_sources but not to the shared list
  // would be compiled yet unseen by every check that reads the app as text.
  const appSources = build.match(/^app_sources=\(\n([\s\S]*?)\n\)$/m);
  assert(appSources, 'The build script lists the native app sources in app_sources');
  for (const [, name] of appSources[1].matchAll(/apps\/research-ui\/macos\/([^"]+)"/g)) {
    assert(nativeAppSourceFiles.includes(name), `Checks that read the native app as text read ${name}`);
  }
  // JavaScriptCore interprets every script unless its process may map JIT
  // pages, so only the analyst runner is signed with that entitlement.
  assert.match(build, /codesign --force --sign - --entitlements "\$\{analyst_runner_entitlements\}"/);
  assert.match(await readFile(join(root, 'apps/research-ui/macos/OriginTraceAnalystRunner.entitlements'), 'utf8'),
    /<key>com\.apple\.security\.cs\.allow-jit<\/key>\s*<true\/>/);
  assert(build.includes('HarSaveSmoke.swift'));
  const clientSmoke=await readFile(join(root,'apps/research-ui/macos/HarSaveSmoke.swift'),'utf8');
  const clientUI=await readFile(join(root,'tools/har-save-ui/HarSaveUITests.swift'),'utf8');
  assert(!clientSmoke.includes('panel.ok('),'Modern Save panels cannot be approved in process');
  assert(clientSmoke.includes('actual == expected') && clientSmoke.includes('children.isEmpty'));
  assert(clientSmoke.includes('let actual = canonicalFile(url)') && clientSmoke.includes('realpath(directory.path, nil)'),
    'The destination guard must accept, and self-check, the /private/var alias of the owned folder');
  assert(clientUI.includes('XCUIApplication(url:') && clientUI.includes('save.click()'));
  assert(clientUI.includes('XCTAttachment(screenshot:') && !clientUI.includes('.write(to:'));
  assert(!clientUI.includes('Data(contentsOf:'),'Byte receipts are checked outside the UI-test sandbox');
  assert.equal([...native.matchAll(/func applicationWillTerminate\(/g)].length,1,'Keep one termination delegate');
  assert.match(native, /let researchUIURL = resourcesURL\.appendingPathComponent\("research-ui", isDirectory: true\)/);
  for (const asset of ['index.html', 'analyst_runner_core.js']) {
    assert(native.includes(`researchUIURL.appendingPathComponent("${asset}")`));
    assert(!native.includes(`resourcesURL.appendingPathComponent("${asset}")`));
  }
  const nativeRoutes = native.slice(native.indexOf('switch requestURL.path'), native.indexOf('case "/api/health"'));
  assert.deepEqual([...nativeRoutes.matchAll(/"\/([^"/]+\.(?:js|css|html))"/g)].map(match => match[1]).sort(), [...publicAssets].sort());
  // The offline reb:// workspace reads the artifact manifest itself, and one
  // record it does not know refuses the whole of it.
  const evidence = await readFile(join(root, 'apps/origin-trace-backend/src/evidence.rs'), 'utf8');
  const words = (text, pattern) => [...text.match(pattern)[1].matchAll(/"([^"]+)"/g)].map(match => match[1]).sort();
  for (const [list, set] of [['ARTIFACT_KINDS', 'artifactKinds'], ['CAPTURE_ORIGINS', 'captureOrigins']]) {
    assert.deepEqual(words(native, new RegExp(`static let ${set}: Set<String> = \\[([\\s\\S]+?)\\n  \\]`)),
      words(evidence, new RegExp(`const ${list}: \\[&str; \\d+\\] = \\[([\\s\\S]+?)\\];`)), `The app knows what ${list} of evidence.rs names`);
  }
  // The dock offers at Full access what reb-api mcp lists only there.
  const {content_reads: reads, session_start: start} = JSON.parse(await readFile(join(root, 'protocol/openapi.json'), 'utf8'))['x-reb-mcp'];
  assert.deepEqual(words(await readFile(join(root, 'apps/research-ui/macos/AgentCore.swift'), 'utf8'), /static let fullOnly: Set<String> = \[([\s\S]+?)\n  \]/),
    [...new Set([...reads.operations, start.tool, ...start.operations])].sort(), 'AgentToolGate.fullOnly is what x-reb-mcp keeps for Full access');
  const backend = await readFile(join(root, 'apps/origin-trace-backend/src/app.rs'), 'utf8');
  // The agent runtime bundles are built from their lockfile, not copied from
  // the source tree. The live page loads them on demand; the offline reb://
  // workspace has no agent, so only the backend serves them.
  const builtAssets = ['agent_runtime_claude.js', 'agent_runtime_chatgpt.js'];
  assert.match(build, /for provider in claude chatgpt; do\s+cp "\$\{repo_root\}\/build\/agent-runtime\/agent_runtime_\$\{provider\}\.js" "\$\{research_ui_resources\}\/agent_runtime_\$\{provider\}\.js"/);
  const backendCount = Number(backend.match(/const UI_ASSETS: \[&str; (\d+)\]/)[1]);
  assert.equal(backendCount, publicAssets.length + builtAssets.length, 'Backend asset array size matches packaged public and built assets');
  const backendRoutes = backend.match(/const UI_ASSETS:[\s\S]+?= \[([\s\S]+?)\];/)[1];
  assert.deepEqual([...backendRoutes.matchAll(/"([^"]+)"/g)].map(match => match[1]).sort(), [...publicAssets, ...builtAssets].sort());
  const config = await readFile(join(root, 'apps/origin-trace-backend/src/config.rs'), 'utf8');
  assert(config.includes('macos.join("../Resources/research-ui")'));
  const coordinator = await readFile(join(root, 'apps/research-ui/macos/LiveSessionCoordinator.swift'), 'utf8');
  assert(coordinator.includes('resourcesURL.appendingPathComponent("research-ui", isDirectory: true)'));
  assert(coordinator.includes('resourcesURL.appendingPathComponent("run-live-session.sh")'));
  // The launcher's parts ship beside it in Resources, where it sources them.
  assert(build.includes('cp "${repo_root}/scripts/live-session/"*.sh "${resources_path}/live-session/"'));
  // The backend starts a replay only through its launcher, which it looks for in
  // Resources; the app says beside which browser the replay program is.
  assert(build.includes('cp "${repo_root}/tools/replay-recording.py" "${resources_path}/replay-recording.py"'));
  const replays = await readFile(join(root, 'apps/origin-trace-backend/src/vm_replay/launch.rs'), 'utf8');
  assert(replays.includes('["", "../Resources"]') && replays.includes('const LAUNCHER: &str = "replay-recording.py"'));
  // A release has the program too, checked before the build and again once the app is
  // signed. An app built from source has none, so nothing here takes one by itself.
  assert(build.includes('replay_program="${REB_APP_REPLAY_PROGRAM:-}"') && build.includes('cp -R "${replay_program}" "${resources_path}/reb-replay"'));
  assert.equal([...build.matchAll(/replay_package\.py" check "\$\{(?:replay_program|resources_path)\}/g)].length, 2);
  assert(replays.includes('own.join("../Resources").join(PROGRAM)') && replays.includes('const PROGRAM: &str = "reb-replay/reb-replay"'));
  assert(native.includes('arguments += ["--replay-browser", browser.path]'));
  // A complete recording session starts the recorder and verifies with the
  // bundle's own copies, from the start panel and from start_live_session.
  const kit = await readFile(join(root, 'apps/origin-trace-backend/src/session_launch/kit.rs'), 'utf8');
  for (const [variable, built, packaged] of PACKAGED_RECORDING_HELPERS) {
    assert(build.includes(`cp "\${repo_root}/build/${built}" "\${macos_path}/${packaged}"`), `${built} is bundled as ${packaged}`);
    assert(build.includes(`"\${macos_path}/${packaged}"`) && build.includes('chmod 755 \\'), `${packaged} is made executable`);
    assert(coordinator.includes(`macOSURL.appendingPathComponent("${packaged}")`), `${packaged} is a required helper of the app`);
    assert(coordinator.includes(`environment["${variable}"] =\n      macOSURL.appendingPathComponent(\n        "${packaged}"\n      ).path`), `${variable} names the bundled ${packaged}`);
    assert(new RegExp(`\\(\\s*"${variable}",\\s*helper\\("${packaged}"\\),?\\s*\\)`).test(kit), `reb-api names the bundled ${packaged}`);
  }
  assert(native.includes('(NSApp.modalWindow ?? window).makeKeyAndOrderFront(nil)'),
    'Activation/reopen must preserve the active modal alert keyboard target');
  assert(coordinator.includes('let prefix = "REB_LIVE_SESSION_FAILURE: "'));
  assert(coordinator.includes('report(.exited(log: try? Data(contentsOf: configuration.logURL), status: process.terminationStatus))'));
  assert(coordinator.includes('failureCause(in: log, fallback: fallback)'));
  assert(build.includes('tools/check-live-session-failure.swift'),
    'The native build must execute the production failure-cause regression cases');
  const warningUI = await readFile(join(root, 'tools/companion-warning-ui/CompanionWarningUITests.swift'), 'utf8');
  assert.equal([...warningUI.matchAll(/app\.typeKey\(\.return, modifierFlags: \[\]\)/g)].length, 2,
    'Real Return must cover both initial activation and modal reopen');
  assert(native.includes('resourcesURL.appendingPathComponent("OriginTrace.icns")'));
  const removedBytes = (await Promise.all([...publicAssets, 'analyst_runner_core.js'].map(async asset => (await stat(join(root, 'apps/research-ui', asset))).size))).reduce((a, b) => a + b, 0);
  await checkHarSaveScreenshotContract();
  await checkNativeDiagnosticsContract();
  await checkStoredEvidenceContract(native, build);
  console.log(`PASS packaging contract: ${assets.length} canonical assets; ${publicAssets.length + 1} redundant copies removed (${removedBytes} bytes)`);
  return {assets, publicAssets, builtAssets};
}

// The backend of an app with a replay program has to find it and its dumps where the
// app was moved to. What it finds with them needs a recording that a browser made:
// tools/check-packaged-replay.py.
async function checkReplayProgram(app, directory) {
  const program = join(app, 'Contents/Resources/reb-replay');
  if (!await access(program).then(() => true, () => false)) {
    assert.notEqual(process.env.REB_EXPECT_REPLAY_PROGRAM, '1', 'This application has to carry a replay program');
    console.log('This application carries no replay program');
    return;
  }
  execFileSync('python3', [join(root, 'tools/replay_package.py'), 'check', program], {stdio: 'pipe'});
  const stores = join(directory, 'replay-program'), endpoint = join(stores, 'endpoint');
  await mkdir(stores);
  const environment = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('REB_')));
  const backend = spawn(join(app, 'Contents/MacOS/OriginTraceBackend'), ['--port', '0', '--endpoint-file', endpoint,
    '--store', join(stores, 'events.jsonl'), '--trace-store', join(stores, 'traces.jsonl'), '--signal-store', join(stores, 'signals.jsonl'),
    '--artifacts', join(stores, 'artifacts'), '--api-collection', join(stores, 'collection.json'), '--local-analyst', join(stores, 'analyst.json')],
  {cwd: stores, env: environment, stdio: 'ignore'});
  const ended = new Promise(done => backend.once('exit', done));
  try {
    let url = '';
    for (let left = 300; !url; left -= 1) {
      assert(left > 0 && backend.exitCode === null, 'The packaged backend did not start');
      await new Promise(done => setTimeout(done, 100));
      url = (await readFile(endpoint, 'utf8').catch(() => '')).trim();
    }
    const {tools} = await (await fetch(new URL('/api/recording/states', url))).json();
    assert.deepEqual(tools, {ready: true, missing: null, browser_global: true, worker_global: true, other_build: null});
    console.log('PASS the packaged backend finds the replay program and the dumps of the application');
  } finally {
    backend.kill();
    await ended;
  }
}

// Shared with the existing launcher check so the HTTP case uses its actual live
// session, not a fake server or a development-tree asset directory.
export async function runPackagedSmoke(app, directory, name, flags = [], environment = {}) {
  const stores = join(directory, name);
  await mkdir(stores, {recursive: true});
  const args = ['--store', join(stores, 'events.jsonl'), '--trace-store', join(stores, 'traces.jsonl'),
    '--signal-store', join(stores, 'signals.jsonl'), '--artifacts', join(stores, 'artifacts'),
    '--api-collection', join(stores, 'collection.json'), '--local-analyst', join(stores, 'analyst.json'), ...flags];
  const child = spawn(join(app, 'Contents/MacOS/OriginTrace'), args, {
    cwd: directory,
    env: {...process.env, REB_APP_SMOKE_TEST: '1', REB_APP_SMOKE_LOCAL_ANALYST_WRITE: '1',
      REB_APP_SMOKE_LIVE_FAILURE: '0', REB_DISABLE_AUTOMATIC_LIVE_SESSION: '1', ...environment},
  });
  let output = '';
  for (const stream of [child.stdout, child.stderr]) stream.on('data', chunk => {output = (output + chunk).slice(-128 * 1024);});
  let timer;
  try {
    await new Promise((resolveExit, reject) => {
      timer = setTimeout(() => {child.kill('SIGKILL'); reject(new Error(`${name}: native smoke timed out\n${output}`));}, 60000);
      child.once('error', reject);
      child.once('exit', (code, signal) => code === 0 ? resolveExit() : reject(new Error(`${name}: app exited ${code}/${signal}\n${output}`)));
    });
  } finally {
    clearTimeout(timer);
    await writeFile(join(directory, `${name}.log`), output);
  }
  assert(!output.includes('SMOKE_ERROR'), output);
  const results = [...output.matchAll(/^SMOKE_OK (.+)$/gm)];
  assert.equal(results.length, 1, `${name}: missing or repeated completed WebKit result\n${output}`);
  const result = JSON.parse(results[0][1]);
  // renderShellStatus replaces the HTML bootstrap title after evidence loads.
  // Match the requested scenario, not whichever mode the app happened to report.
  const titles = {offline: 'Origin Trace', fallback: 'Origin Trace',
    demo: 'Origin Trace - Demo Evidence', live: 'Origin Trace - Live Session'};
  assert(Object.hasOwn(titles, name), `Unknown packaged smoke scenario: ${name}`);
  assert.equal(result.title, titles[name]);
  assert.equal(result.nativeShell, true);
  assert.deepEqual(result.nativeHarSave,{available:true,invalidPayloadRefused:true,subframeRefused:true});
  assert.equal(result.stylesLoaded, true);
  assert.equal(result.smokeExerciseError, null, output);
  assert.equal(result.retiredLiveControlsAbsent, true);
  assert.deepEqual(result.nativeWorkspace, {visible:true,nativeConsolePresent:true,exportPresent:true,retiredDebuggerAbsent:true});
  assert.equal(result.apiCollectionContractValid, true);
  assert.equal(result.localAnalystContractValid, true);
  assert.equal(result.localAnalystRunnerAvailable, true);
  assert.equal(result.localAnalystRunOutcome, 'completed');
  assert.deepEqual(JSON.parse(result.localAnalystRunResult), {seed: 'native-verified'});
  assert.equal(result.decoderTransformText, 'Hello');
  assertFloat32Smoke(name, result.float32);
  assert.equal(new URL(result.location).searchParams.get('native'), '1');
  const {publicAssets} = await checkPackageContract();
  assert.equal(result.packageAssetCount, publicAssets.length);
  assert.equal(result.packagePrivateAssetsBlocked, true);
  console.log(`PASS packaged WebKit ${name}: assets, native marker, API routes, Decoder and saved Analyst execution`);
  return {result, output};
}

export function assertFloat32Smoke(name, value) {
  assert(['offline','demo','fallback','live'].includes(name));
  assert.deepEqual(value, {module_ready:true,mode:name==='live'?'live_http':'stored_native',run_disabled:false,
    output:{profile:'binary32-finite-steps-v1',input_sha256:'6d58692645c9d1cfaf13541cbd258f86193ef63c2f1d38f6bbca9617372d7bd6',reference_sha256:'df3f619804a92fdb4057192dc43dd748ea778adc52bc498ce80524c014b81119',
      input_bits:'80000000',reference_bits:'00000000',input_sign_bit:1,reference_sign_bit:0,
      input_class:'zero',reference_class:'zero',raw_bytes_equal:false,all_bits_equal:false,all_numeric_equal:true,
      all_within_tolerance:true,finite_pairs:1,excluded_nonfinite_pairs:0,absolute_delta:0,relative_delta:0,ulp_distance:0,rms_delta:0}});
}

// xcresulttool names exported files by UUID; its manifest associates each
// file with the explicit XCTAttachment name. Auto screenshots are not evidence
// for a requested phase. See Apple's xcresulttool export attachments command.
export async function validateHarSaveScreenshots(manifest, directory) {
  assert(Array.isArray(manifest),'XCTest attachment manifest must be an array');
  const attachments=manifest.flatMap(test=>Array.isArray(test.attachments)?test.attachments:[]);
  const phases=['save','writeFailure','replacementSave'],used=new Set(),result=[];
  for(const phase of phases){
    const expected=phase+'-native-save-panel';
    const suffix=new RegExp('^'+expected+'_[0-9]+_[0-9a-fA-F-]{36}\\.png$');
    const matching=attachments.filter(item=>item.suggestedHumanReadableName===expected ||
      item.suggestedHumanReadableName===expected+'.png' || suffix.test(item.suggestedHumanReadableName));
    assert.equal(matching.length,1,'Expected one named XCTest screenshot for '+phase);
    const name=matching[0].exportedFileName;
    assert(typeof name==='string' && /^[A-Za-z0-9_-][A-Za-z0-9_.-]*\.png$/.test(name) && !used.has(name),'Unsafe or reused screenshot filename');
    used.add(name);
    const bytes=await readFile(join(directory,name));
    assert(bytes.length>8 && bytes.subarray(0,8).equals(Buffer.from([137,80,78,71,13,10,26,10])),'Missing, empty or invalid PNG for '+phase);
    result.push({phase,attachment:matching[0].suggestedHumanReadableName,exported_file:name,bytes:bytes.length});
  }
  return result;
}

async function checkHarSaveScreenshotContract(){
  const directory=await mkdtemp(join(tmpdir(),'reb-attachment-contract-'));
  const png=Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=','base64');
  const phases=['save','writeFailure','replacementSave'];
  const attachments=phases.map((phase,index)=>({suggestedHumanReadableName:phase+'-native-save-panel_0_00000000-0000-0000-0000-00000000000'+index+'.png',exportedFileName:phase+'.png'}));
  try{
    for(const phase of phases)await writeFile(join(directory,phase+'.png'),png);
    assert.equal((await validateHarSaveScreenshots([{attachments}],directory)).length,3);
    const automatic=Array.from({length:4},(_,index)=>({suggestedHumanReadableName:'Automatic screenshot '+index,exportedFileName:'save.png'}));
    await assert.rejects(validateHarSaveScreenshots([{attachments:[...attachments.slice(0,2),...automatic]}],directory),/named XCTest screenshot/);
    await assert.rejects(validateHarSaveScreenshots([{attachments:[...attachments,attachments[0]]}],directory),/named XCTest screenshot/);
    await assert.rejects(validateHarSaveScreenshots([{attachments:attachments.map((item,index)=>index?item:{...item,exportedFileName:'../save.png'})}],directory),/Unsafe/);
    await assert.rejects(validateHarSaveScreenshots([{attachments:attachments.map(item=>({...item,exportedFileName:'save.png'}))}],directory),/reused/);
    await writeFile(join(directory,'save.png'),'');await assert.rejects(validateHarSaveScreenshots([{attachments}],directory),/invalid PNG/);
    await writeFile(join(directory,'save.png'),'not a PNG');await assert.rejects(validateHarSaveScreenshots([{attachments}],directory),/invalid PNG/);
  }finally{await rm(directory,{recursive:true,force:true});}
}

// XCUIApplication does not forward the app's streams, so an XCTest failure shows
// only its symptom. The app retains its stage trace and any SMOKE_ERROR in
// native-smoke.log; name that native cause beside the XCTest failure.
function nativeHarSaveDiagnostics(output){
  let text;
  try{text=readFileSync(join(output,'native-smoke.log'),'utf8');}
  catch(error){return '\nApp-side native smoke log unavailable: '+(error.code??error.message);}
  // Periodic page resource loads are not stage evidence and can displace it.
  const lines=text.split('\n').filter(line=>line&&!line.startsWith('SMOKE_RESOURCE '));
  const last=lines.findLast(line=>line.startsWith('NATIVE_HAR_SAVE_TRACE '));
  const errors=lines.filter(line=>line.includes('SMOKE_ERROR'));
  return ['','--- App-side native smoke (native-smoke.log) ---','Last stage: '+(last??'none recorded'),
    'App failure: '+(errors.join('\n')||'none recorded'),'Recent app lines:',...lines.slice(-60)].join('\n');
}

// The code and constant strings of a Mach-O file, without its signature.
function machoCode(file) {
  return ['__text', '__cstring', '__const'].map(section =>
    execFileSync('otool', ['-X', '-s', '__TEXT', section, file], {encoding: 'latin1', maxBuffer: 1 << 28}).split('\n').slice(1).join('\n')).join('\0');
}

// The recorder and its verifier: build output, bundle name, and the launcher
// variable that points at the bundled copy.
const PACKAGED_RECORDING_HELPERS = [
  ['REB_RECORDER_BINARY', 'reb-recorder', 'OriginTraceRecorder'],
  ['REB_RECORDING_VERIFY_BINARY', 'reb-recording-verify', 'OriginTraceRecordingVerify'],
];

// reb:// answers Rust-only operations through the bundled backend, and its own
// network window keeps the record types the Rust window keeps.
async function checkStoredEvidenceContract(native, build) {
  const forwarder = await readFile(join(root, 'apps/research-ui/macos/StoredEvidenceBackend.swift'), 'utf8');
  const spec = JSON.parse(await readFile(join(root, 'protocol/openapi.json'), 'utf8'));
  const routes = name => [...forwarder.match(new RegExp(`static let ${name}: Set<String> = \\[([^\\]]+)\\]`))[1].matchAll(/"([^"]+)"/g)].map(match => match[1]);
  for (const [name, method] of [['getRoutes', 'get'], ['postRoutes', 'post']]) {
    for (const route of routes(name)) {
      assert(spec.paths[route]?.[method], `${route} is a ${method} operation`);
      assert(!native.includes(`case "${route}"`), `${route} has no second native answer`);
    }
  }
  assert(build.includes('"${swift_source}" "${stored_evidence_backend_source}"'), 'The app compiles the forwarder');
  assert(!native.includes('case "/api/events"'), 'every event read, the bare poll included, comes from the bundled backend');
  assert(build.includes('tools/check-stored-evidence-backend.swift') && build.includes('check-stored-evidence-backend" "${macos_path}/OriginTraceBackend"'),
    'The native build runs the forwarder against the packaged backend');
}

async function checkNativeDiagnosticsContract(){
  const directory=await mkdtemp(join(tmpdir(),'reb-native-diagnostics-contract-'));
  try{
    assert.match(nativeHarSaveDiagnostics(directory),/native smoke log unavailable: ENOENT/);
    await writeFile(join(directory,'native-smoke.log'),['NATIVE_HAR_SAVE_PHASE cancel',
      'NATIVE_HAR_SAVE_TRACE save await-xcode-save-click mode=kCFRunLoopDefaultMode sheet=true modal=false',
      ...Array.from({length:100},()=>'SMOKE_RESOURCE reb://app/api/events?limit=5000'),
      'NATIVE_HAR_SAVE_TRACE save atomic-write mode=kCFRunLoopDefaultMode sheet=true modal=false',
      'SMOKE_ERROR native HAR save: unexpected write destination',''].join('\n'));
    const diagnostics=nativeHarSaveDiagnostics(directory);
    assert.match(diagnostics,/^Last stage: NATIVE_HAR_SAVE_TRACE save atomic-write /m);
    assert.match(diagnostics,/^App failure: SMOKE_ERROR native HAR save: unexpected write destination$/m);
    assert.match(diagnostics,/^NATIVE_HAR_SAVE_PHASE cancel$/m);
    assert.doesNotMatch(diagnostics,/SMOKE_RESOURCE/);
  }finally{await rm(directory,{recursive:true,force:true});}
}

async function runHarSaveSmoke(app, directory) {
  const stores=join(directory,'har-save'),output=join(directory,'har-save-panels');
  await mkdir(stores);await mkdir(output);
  // One completed GET: every phase saves the bundled backend's archive of this store.
  const event=(sequence,type,status,payload)=>JSON.stringify({protocol_version:3,session_id:'1',sequence_number:String(sequence),
    monotonic_time_ns:String(sequence*1000),navigation_id:'0',frame_id:'9',artifact_id:'0',parent_event_id:'0',request_id:'1',process_id:7,
    thread_id:1,tab_id:1,category:'network',type,flags:0,status_code:status,error_code:0,encoded_data_length:'0',decoded_body_length:'0',
    resource_type:11,initiator_process_id:0,initiator_request_id:0,payload_encoding:'hex',payload:Buffer.from(payload).toString('hex'),
    payload_size:Buffer.byteLength(payload),payload_truncated:false});
  await writeFile(join(stores,'events.jsonl'),event(1,'request_started',0,'GET fixture.test')+'\n'+event(2,'request_completed',200,'completed')+'\n');
  const child=spawn('xcodebuild',['test','-project',join(root,'tools/har-save-ui/HarSaveUITests.xcodeproj'),
    // One architecture: this Mac's. A Debug build otherwise compiles x86_64 too.
    '-scheme','HarSaveUITests','-destination',`platform=macOS,arch=${execFileSync('uname',['-m'],{encoding:'utf8'}).trim()}`,
    'ONLY_ACTIVE_ARCH=YES',
    '-derivedDataPath',join(directory,'har-save-derived'),
    '-resultBundlePath',join(directory,'har-save-ui.xcresult'),
    '-parallel-testing-enabled','NO'],{cwd:directory,env:{...process.env,
      TEST_RUNNER_REB_HAR_SAVE_APP:app,TEST_RUNNER_REB_HAR_SAVE_OUTPUT:output,
      TEST_RUNNER_REB_HAR_SAVE_STORES:stores}});
  let log='',timer,exportError=null;
  for(const stream of [child.stdout,child.stderr])stream.on('data',chunk=>{log=(log+chunk).slice(-256*1024);});
  try {
    await new Promise((done,reject)=>{
      timer=setTimeout(()=>{child.kill('SIGKILL');reject(new Error('Xcode native Save-panel test timed out\n'+log+nativeHarSaveDiagnostics(output)));},240000);
      child.once('error',reject);
      child.once('close',(code,signal)=>code===0?done():reject(new Error(`Xcode native Save-panel test exited ${code}/${signal}\n${log}${nativeHarSaveDiagnostics(output)}`)));
    });
  } finally {
    clearTimeout(timer);await writeFile(join(directory,'har-save.log'),log);
    // Use Xcode's supported attachment export outside the UI-test sandbox.
    // Preserve the primary test failure if diagnostic export also fails.
    try {
      execFileSync('xcrun',['xcresulttool','export','attachments','--path',join(directory,'har-save-ui.xcresult'),
        '--output-path',join(output,'attachments')],{cwd:directory,timeout:30000,stdio:'pipe'});
    } catch(error) {exportError=error;await writeFile(join(output,'attachment-export-error.log'),String(error));}
  }
  if(exportError)throw new Error('XCTest screenshot export failed',{cause:exportError});
  // XCTest only waits for the app to exit, so a native failure after the last
  // Save click still passes the UI test and leaves no receipt.
  let receipt;
  try{receipt=JSON.parse(await readFile(join(output,'result.json'),'utf8'));}
  catch(error){throw new Error('Native Save-panel receipt is missing or malformed'+nativeHarSaveDiagnostics(output),{cause:error});}
  assert.deepEqual(receipt,{savedExactBytes:true,cancelNoWrite:true,busyRefused:true,
    navigationNoWrite:true,writeFailureRefused:true,replacementSaved:true,panelCount:5});
  const attachmentDirectory=join(output,'attachments');
  const manifest=JSON.parse(await readFile(join(attachmentDirectory,'manifest.json'),'utf8'));
  const screenshots=await validateHarSaveScreenshots(manifest,attachmentDirectory);
  for(const item of screenshots)await cp(join(attachmentDirectory,item.exported_file),join(output,item.phase+'-panel.png'));
  await writeFile(join(output,'phase-attachments.json'),JSON.stringify(screenshots,null,2)+'\n');
  console.log('PASS Xcode UI-tested real native Save panels for a Traffic HAR streamed from the bundled backend: exact bytes, Cancel/no-write, pending refusal, navigation cancellation/retry and write failure; overwrite not exercised');
}

async function main() {
  const contract = await checkPackageContract();
  if (process.argv.includes('--contract-only')) return;
  assert.equal(process.platform, 'darwin', 'Packaged runtime checks require macOS; --contract-only does not validate native runtime');
  const temporary = await mkdtemp(join(tmpdir(), 'origin-trace-package-'));
  const app = join(temporary, 'relocated', 'Origin Trace.app');
  const reports = join(root, 'build/package-qa');
  await mkdir(reports, {recursive: true});
  try {
    // Relocate the signed product and use an unrelated cwd. No source UI override.
    await cp(join(root, 'build/Origin Trace.app'), app, {recursive: true});
    const resources = join(app, 'Contents/Resources');
    assert.deepEqual((await readdir(join(resources, 'research-ui'))).sort(), [...contract.assets, ...contract.builtAssets].sort());
    for (const asset of contract.assets) {
      assert.deepEqual(await readFile(join(resources, 'research-ui', asset)), await readFile(join(root, 'apps/research-ui', asset)), asset);
      await assert.rejects(access(join(resources, asset)), {code: 'ENOENT'});
    }
    // The agent bundles are the ones this build produced from the lockfile.
    for (const asset of contract.builtAssets) {
      assert.deepEqual(await readFile(join(resources, 'research-ui', asset)), await readFile(join(root, 'build/agent-runtime', asset)), asset);
    }
    assert((await stat(join(resources, 'AgentRuntimeLicenses.txt'))).size > 0, 'the bundled packages ship their license notices');
    const graphLayoutLicenses = await readFile(join(resources, 'GraphLayoutLicenses.txt'), 'utf8');
    assert(graphLayoutLicenses.includes('Mozilla Public License Version 2.0') && graphLayoutLicenses.includes('{fmt} contributors'), 'the vendored graph layout code ships its license notices');
    assert((await stat(join(resources, 'OriginTrace.icns'))).size > 0);
    await access(join(resources, 'run-live-session.sh'), constants.X_OK);
    // The launcher ships whole: the entry and every part it sources, unchanged.
    const launcherParts = (await readdir(join(root, 'scripts/live-session'))).sort();
    assert.deepEqual((await readdir(join(resources, 'live-session'))).sort(), launcherParts);
    for (const [packaged, source] of [['run-live-session.sh', 'scripts/run-live-session.sh'],
      ...launcherParts.map(part => [`live-session/${part}`, `scripts/live-session/${part}`])]) {
      assert.deepEqual(await readFile(join(resources, packaged)), await readFile(join(root, source)), packaged);
    }
    await access(join(resources, 'replay-recording.py'), constants.X_OK);
    assert.deepEqual(await readFile(join(resources, 'replay-recording.py')), await readFile(join(root, 'tools/replay-recording.py')));
    execFileSync('codesign', ['--verify', '--deep', '--strict', app], {cwd: temporary, stdio: 'pipe'});
    await checkReplayProgram(app, temporary);
    // The recorder and verifier are this build's, sealed into the signature.
    for (const [, built, packaged] of PACKAGED_RECORDING_HELPERS) {
      const bundled = join(app, 'Contents/MacOS', packaged);
      await access(bundled, constants.X_OK);
      // Signing the bundle gives each helper a new code signature, so the files
      // differ in their signed bytes: the machine code and the constant strings
      // are what must be this build's. (A byte comparison with assert.deepEqual
      // would also run out of memory building its diff.)
      const bundledCode = machoCode(bundled);
      assert(bundledCode.length > 1000 && bundledCode === machoCode(join(root, 'build', built)), `${packaged} holds the code of the ${built} of this build`);
      execFileSync('codesign', ['--verify', '--strict', bundled], {cwd: temporary, stdio: 'pipe'});
    }
    const entitlements = binary => execFileSync('codesign', ['-d', '--entitlements', '-', '--xml', join(app, 'Contents/MacOS', binary)],
      {cwd: temporary, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']});
    assert(entitlements('OriginTraceAnalystRunner').includes('com.apple.security.cs.allow-jit'), 'the sealed app keeps the runner entitlement');
    assert(!entitlements('OriginTrace').includes('allow-jit'), 'only the analyst runner may map JIT pages');
    execFileSync(join(app, 'Contents/MacOS/OriginTrace'), ['--check-native-ui-url'], {cwd: temporary, stdio: 'inherit'});
    const offline = await runPackagedSmoke(app, temporary, 'offline');
    assert.equal(new URL(offline.result.location).protocol, 'reb:');
    assert.equal(offline.result.captureMode, 'idle');
    await runHarSaveSmoke(app,temporary);
    const demo = join(temporary, 'demo');
    await mkdir(demo);
    const events = execFileSync(join(root, 'build/reb-event-producer'));
    execFileSync(join(app, 'Contents/MacOS/OriginTraceEventBroker'), ['--store', join(demo, 'events.jsonl'),
      '--trace-store', join(demo, 'traces.jsonl'), '--signal-store', join(demo, 'signals.jsonl')], {input: events});
    const sample = await runPackagedSmoke(app, temporary, 'demo', ['--demo-evidence']);
    assert.equal(sample.result.captureMode, 'demo');
    assert(sample.result.requests > 0, 'Demo must display the producer evidence');
    const fallback = await runPackagedSmoke(app, temporary, 'fallback', [], {REB_APP_SMOKE_LIVE_FAILURE: '1'});
    assert.match(fallback.output, /SMOKE_LIVE_FAILURE Brave Browser Development is not executable/);
    assert.equal(new URL(fallback.result.location).protocol, 'reb:');
    assert.equal(fallback.result.captureMode, 'idle');
    // Installed Chrome/Brave supplies only a disposable browser process. The
    // launcher opens no DevTools endpoint; this is not native probe acceptance.
    const launcher = spawn(process.execPath, [join(root, 'tools/check-origin-trace-launcher.mjs'), root, app], {
      cwd: temporary, env: {...process.env, REB_CHECK_PACKAGED_APP_UI: '1'}, stdio: 'inherit',
    });
    await new Promise((resolveExit, reject) => {
      launcher.once('error', reject);
      launcher.once('exit', code => code === 0 ? resolveExit() : reject(new Error(`Packaged launcher check exited ${code}`)));
    });
    console.log('PASS relocated signed package: native offline/demo/startup-failure fallback, live HTTP WebKit and out-of-repository launcher');
  } finally {
    for (const name of ['offline', 'demo', 'fallback', 'har-save']) {
      const log = join(temporary, `${name}.log`);
      try {await cp(log, join(reports, `${name}.log`));} catch (error) {if (error.code !== 'ENOENT') throw error;}
    }
    try {await cp(join(temporary,'har-save-ui.xcresult'),join(reports,'har-save-ui.xcresult'),{recursive:true});}
    catch (error) {if(error.code!=='ENOENT')throw error;}
    try {await cp(join(temporary,'har-save-panels'),join(reports,'har-save-panels'),{recursive:true});}
    catch (error) {if(error.code!=='ENOENT')throw error;}
    await rm(temporary, {recursive: true, force: true});
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
