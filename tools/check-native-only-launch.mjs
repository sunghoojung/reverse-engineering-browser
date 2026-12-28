import assert from 'node:assert/strict';
import {readFile, readdir, access, cp, mkdir, mkdtemp, realpath, stat, writeFile, rm, symlink} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {execFileSync, spawn, spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {dirname, join} from 'node:path';
import {liveSessionLauncherParts, readLiveSessionLauncher} from './live-session-launcher.mjs';
const root = fileURLToPath(new URL('..', import.meta.url));
// The packaged app always runs the launcher with macOS /bin/bash 3.2.
const shell = process.platform === 'darwin' ? '/bin/bash' : 'bash';
const read = name => readFile(join(root, name), 'utf8');
// The entry with its parts inlined, as bash runs them.
const launch = await readLiveSessionLauncher();
assert.doesNotMatch(launch, /--remote-debugging-(?:port|pipe)|--devtools-active-port|--debugger-transport|--capture-network-content/);
assert.match(launch, /vm_capture_mode="native-stealth"/);
assert.match(launch, /--native-console-live-directory/);
// The session summary names the resolved executable that was started.
assert.match(launch, /^echo "Brave executable: \$\{brave_binary\}"$/m);
for (const env of [{REB_CDP_NETWORK_CAPTURE:'1'}, {REB_DEBUGGER_TRANSPORT_BINARY:'/tmp/retired-cdp'}]) {
  const result = spawnSync(shell, [join(root, 'scripts/run-live-session.sh')], {env:{...process.env,...env}, encoding:'utf8'});
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /CDP capture and debugger transport were removed/);
}
for (const file of ['apps/reb-debugger-transport/main.cpp','src/transport/debugger_transport.cpp','include/reb/debugger_transport.hpp']) {
  await assert.rejects(access(join(root, file)), {code:'ENOENT'});
}
for (const file of ['Makefile','mk/native.mk','mk/workflows.mk']) {
  assert.doesNotMatch(await read(file), /reb-debugger-transport|DEBUGGER_TRANSPORT_BINARY|debugger-transport:/);
}
const pack = await read('scripts/build-research-app.sh');
assert.doesNotMatch(pack, /cp[^\n]*OriginTraceDebuggerTransport/);
assert.match(pack, /rm -f "\$\{macos_path\}\/OriginTraceDebuggerTransport"/);
assert.match(pack, /OriginTraceNativeConsole/);
console.log('PASS native-only launch: no CDP flags, retired options rejected, transport absent, native console preserved');

// Every start of a disposable Brave tells AppKit not to ask about windows of an
// earlier crash. That question takes all input of the application, and a crash
// of any other session brings it up. AppKit reads the argument after the name as
// a property list; Chromium opens a plain word like YES as a page of its own.
{
  const starts = {
    // Only for a macOS start: off the Mac Chromium would open the value as a page.
    'scripts/live-session/browser.sh': /^if \[\[ "\$\{host_system\}" == Darwin \]\]; then\n  brave_arguments\+=\(-ApplePersistenceIgnoreState "(.+?)"\)\nfi$/m,
    'scripts/run-native-console.sh': /^"\$\{brave_binary\}" [^&]*? -ApplePersistenceIgnoreState "(.+?)" /m,
    'apps/origin-trace-backend/src/native_console.rs': /\.args\(\["-ApplePersistenceIgnoreState", "(.+?)"\]\)/,
  };
  for (const [file, start] of Object.entries(starts)) {
    assert.equal((await read(file)).match(start)?.[1], '<true/>', `${file} keeps the macOS crash question away`);
  }
  console.log('PASS crash question: every disposable Brave start keeps the macOS dialog away');
}

// The entry checks every part it sources before it sources any, and finds
// them beside its own physical path. A symlink run by a relative path from
// another folder still reaches the launcher's validation; a copy without its
// parts stops at once with the cause, even run from a folder that holds a
// live-session/ of its own, and a copy missing one part names it.
{
  const parts = await liveSessionLauncherParts();
  const entry = await read('scripts/run-live-session.sh');
  const checked = entry.match(/^for live_session_part in ([a-z -]+); do$/m);
  assert(checked, 'The entry checks its parts before it sources them');
  assert.deepEqual(checked[1].split(' ').map(name => `${name}.sh`), parts, 'The entry checks exactly the parts it sources, in order');
  assert.deepEqual((await readdir(join(root, 'scripts/live-session'))).sort(), [...parts].sort(),
    'scripts/live-session holds only the parts the entry sources');
  const folder = await realpath(await mkdtemp(join(tmpdir(), 'reb-launcher-parts-')));
  try {
    const sessions = join(folder, 'sessions');
    const run = (script, cwd) => spawnSync(shell, [script], {cwd, encoding:'utf8',
      env:{...process.env, REB_CDP_NETWORK_CAPTURE:'1', REB_LIVE_SESSION_ROOT:sessions}});
    const reachesValidation = result => {
      assert.equal(result.status, 2, result.stderr);
      assert.match(result.stderr, /CDP capture and debugger transport were removed/);
    };
    await symlink(join(root, 'scripts/run-live-session.sh'), join(folder, 'linked launcher'));
    reachesValidation(run('linked launcher', folder));
    const copy = join(folder, 'copy');
    await mkdir(copy);
    await cp(join(root, 'scripts/run-live-session.sh'), join(copy, 'run-live-session.sh'));
    const missing = name => `REB_LIVE_SESSION_FAILURE: The live session launcher ${join(copy, 'run-live-session.sh')} ` +
      `is missing its part live-session/${name}, which must sit beside it as in scripts/ of a checkout or ` +
      'Contents/Resources/ of Origin Trace.app. Copy the launcher together with its live-session folder.';
    const refused = (result, name) => {
      assert.equal(result.status, 1, result.stderr);
      assert.deepEqual(result.stderr.trimEnd().split('\n'), [missing(name)]);
      assert.equal(result.stdout, '');
    };
    refused(run(join(copy, 'run-live-session.sh'), join(root, 'scripts')), parts[0]);
    await cp(join(root, 'scripts/live-session'), join(copy, 'live-session'), {recursive:true});
    reachesValidation(run(join(copy, 'run-live-session.sh'), folder));
    await rm(join(copy, 'live-session', parts.at(-1)));
    refused(run(join(copy, 'run-live-session.sh'), folder), parts.at(-1));
    await assert.rejects(access(sessions), {code:'ENOENT'}, 'A refused launch creates no session folder');
  } finally {
    await rm(folder, {recursive:true, force:true});
  }
  console.log('PASS launcher parts: checked before any runs, found beside the physical entry from any folder, and a copy without them is refused naming the part');
}

const section = (start, end) => {
  const from = launch.indexOf(start);
  const to = launch.indexOf(end, from + start.length);
  assert(from >= 0 && to > from, `Missing live launcher boundary: ${start}`);
  return launch.slice(from, to);
};
// The V8 flag list is assembled before any helper starts and joined into the
// Brave arguments at launch; run the pieces together. Invocation capture is
// added after the scan that decides whether saved sites can be armed.
const flagsCode = section('native_js_flags=()', 'locate_brave_v8_image() {') +
  section('js_invocation_session_state=""', 'if [[ ${#native_js_flags[@]} -gt 0 ]]; then\n  require_brave_v8_flags') +
  section('if [[ ${#native_js_flags[@]} -gt 0 ]]; then\n  brave_arguments+=', 'if [[ "${capture_canvas_images}"');
// Budget options are absent here: the variables are not declared, and the
// slice runs under set -u. That must not add a switch or abort.
for (const quiet of [0, 1]) for (const dispatch of [0, 1]) for (const indirect of [0, 1]) {
  const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); native_quiet_mode=${quiet}; native_wasm_dispatch=${dispatch}; native_wasm_call_indirect=${indirect}; native_guest_adapter=""; ${flagsCode}
printf '%s' "${'${brave_arguments[*]-}'}"`], {encoding:'utf8'});
  assert.equal(result.status, 0, result.stderr);
  const flags = [quiet ? '--reb-ignore-debugger-statements' : '', dispatch ? '--reb-wasm-br-table-dispatch' : '',
    indirect ? '--reb-wasm-call-indirect-dispatch' : ''].filter(Boolean);
  assert.equal(result.stdout, flags.length ? '--js-flags=' + flags.join(' ') : '');
  assert.doesNotMatch(result.stdout, /--reb-wasm-(?:samples|function|module-allowlist|budget-reset)/);
}
{
  const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); native_quiet_mode=0; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; wasm_budget_reset_file=/tmp/reset; ${flagsCode}
printf '%s' "${'${brave_arguments[*]-}'}"`], {encoding:'utf8'});
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, '--reb-wasm-budget-reset-file=/tmp/reset');
}
{
  const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); native_quiet_mode=0; native_wasm_dispatch=1; native_wasm_call_indirect=1; native_guest_adapter=""; native_wasm_samples_per_function=2; native_wasm_samples_per_indirect_site=3; native_wasm_function_allow=1,2; native_wasm_function_deny=9; native_wasm_module_allowlist=/tmp/mods.txt; wasm_budget_reset_file=/tmp/reset; ${flagsCode}
printf '%s\\n' "${'${brave_arguments[@]}'}"`], {encoding:'utf8'});
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trimEnd().split('\n'), [
    '--js-flags=--reb-wasm-br-table-dispatch --reb-wasm-call-indirect-dispatch',
    '--reb-wasm-samples-per-function=2',
    '--reb-wasm-samples-per-indirect-site=3',
    '--reb-wasm-function-allow=1,2',
    '--reb-wasm-function-deny=9',
    '--reb-wasm-module-allowlist=/tmp/mods.txt',
    '--reb-wasm-budget-reset-file=/tmp/reset']);
}
{
  // Every record replaces the pacing; filters still apply.
  const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); native_quiet_mode=0; native_wasm_dispatch=1; native_wasm_call_indirect=1; native_guest_adapter=""; native_wasm_every_record=1; native_wasm_function_deny=9; wasm_budget_reset_file=/tmp/reset; ${flagsCode}
printf '%s\\n' "${'${brave_arguments[@]}'}"`], {encoding:'utf8'});
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trimEnd().split('\n'), [
    '--js-flags=--reb-wasm-br-table-dispatch --reb-wasm-call-indirect-dispatch',
    '--reb-wasm-every-record',
    '--reb-wasm-function-deny=9',
    '--reb-wasm-budget-reset-file=/tmp/reset']);
}
for (const [variable, options] of [['REB_NATIVE_WASM_DISPATCH', {REB_NATIVE_WASM_DISPATCH:'invalid'}],
  ['REB_NATIVE_WASM_DISPATCH', {REB_NATIVE_WASM_DISPATCH:'1',REB_CAPTURE_CATEGORY_MASK:'1'}],
  ['REB_NATIVE_WASM_CALL_INDIRECT', {REB_NATIVE_WASM_CALL_INDIRECT:'invalid'}],
  ['REB_NATIVE_WASM_CALL_INDIRECT', {REB_NATIVE_WASM_CALL_INDIRECT:'1',REB_CAPTURE_CATEGORY_MASK:'1'}]]) {
  const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,...options},encoding:'utf8'});
  assert.equal(result.status,2,result.stderr);
  assert.match(result.stderr,new RegExp(variable));
}
for (const [options, pattern] of [
  [{REB_NATIVE_WASM_SAMPLES_PER_FUNCTION:'1025', REB_NATIVE_WASM_DISPATCH:'1'}, /must be from 1 to 1024/],
  [{REB_NATIVE_WASM_SAMPLES_PER_FUNCTION:'2'}, /require REB_NATIVE_WASM_DISPATCH/],
  [{REB_NATIVE_WASM_FUNCTION_ALLOW:'1,1', REB_NATIVE_WASM_DISPATCH:'1'}, /unique/],
  [{REB_NATIVE_WASM_FUNCTION_ALLOW:'16777216', REB_NATIVE_WASM_DISPATCH:'1'}, /16777216/],
  [{REB_NATIVE_WASM_MODULE_ALLOWLIST:'relative.txt', REB_NATIVE_WASM_DISPATCH:'1'}, /REB_NATIVE_WASM_MODULE_ALLOWLIST/],
  [{REB_NATIVE_WASM_EVERY_RECORD:'2', REB_NATIVE_WASM_DISPATCH:'1'}, /REB_NATIVE_WASM_EVERY_RECORD must be 0 or 1/],
  [{REB_NATIVE_WASM_EVERY_RECORD:'1'}, /require REB_NATIVE_WASM_DISPATCH/],
  [{REB_NATIVE_WASM_EVERY_RECORD:'1', REB_NATIVE_WASM_SAMPLES_PER_FUNCTION:'2', REB_NATIVE_WASM_DISPATCH:'1'},
    /takes no REB_NATIVE_WASM_SAMPLES_PER_FUNCTION/],
]) {
  const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env, REB_NATIVE_WASM_DISPATCH:'0', REB_NATIVE_WASM_CALL_INDIRECT:'0', ...options}, encoding:'utf8'});
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, pattern);
}
console.log('PASS native Wasm launch is explicit opt-in, category-gated, and composes with quiet mode');

// The session context's labels: a content session names request content and
// no limit, since it keeps every body whole; a metadata session names none.
{
  const labels = section('# Labels for the session context; they enable nothing in the backend.', '# The session header says');
  const run = variables => {
    const result = spawnSync(shell, ['-c', `set -eu; ui_arguments=(); capture_canvas_images=0; console_document_start=0; request_stacks_state=off; complete_recording_state=off; light_recording_state=off;
      native_wasm_dispatch=0; native_wasm_call_indirect=0; native_wasm_samples_per_function=; native_wasm_samples_per_indirect_site=;
      native_wasm_function_allow=; native_wasm_function_deny=; native_wasm_module_allowlist=; native_wasm_every_record=0; recording_directory=/session/recording; js_dispatch_left_out=0; js_dispatch_workers=off; ${variables}; ${labels}
printf '%s\\n' "${'${ui_arguments[@]-}'}"`], {encoding:'utf8'});
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trimEnd().split('\n').filter(Boolean);
  };
  assert.deepEqual(run('capture_request_content=1'), ['--session-request-content']);
  assert.deepEqual(run('capture_request_content=0'), [], 'a metadata session names no content');
  assert.deepEqual(run('capture_request_content=1; complete_recording_state=on'),
    ['--session-request-content', '--session-complete-recording', '--recording-directory', '/session/recording'],
    'a complete recording is labeled, and its folder named for capture clear, only once the launcher verified the browser');
  assert.deepEqual(run('capture_request_content=1; complete_recording_state=off; complete_recording=1'), ['--session-request-content'],
    'the setting alone names no recording folder');
  assert.deepEqual(run('capture_request_content=1; light_recording_state=on'),
    ['--session-request-content', '--session-light-recording', '--recording-directory', '/session/recording'],
    'a light recording is labeled as one, never as a complete one');
  // The Wasm sampling labels name the streams and the allowances and filters
  // the launcher passes Brave, counted rather than listed.
  const quiet = 'capture_request_content=0';
  assert.deepEqual(run(`${quiet}; native_wasm_dispatch=1; native_wasm_call_indirect=1; native_wasm_samples_per_function=064;
    native_wasm_samples_per_indirect_site=16; native_wasm_function_allow=1,2,3; native_wasm_function_deny=9; native_wasm_module_allowlist=/tmp/mods.txt`),
    ['--session-wasm-dispatch', '--session-wasm-call-indirect', '--session-wasm-samples-per-function', '64',
      '--session-wasm-samples-per-indirect-site', '16', '--session-wasm-function-allow-count', '3',
      '--session-wasm-function-deny-count', '1', '--session-wasm-module-allowlist']);
  assert.deepEqual(run(`${quiet}; native_wasm_dispatch=1`), ['--session-wasm-dispatch'], 'unnamed allowances are not labeled');
  assert.deepEqual(run(`${quiet}; native_wasm_dispatch=1; native_wasm_call_indirect=1; native_wasm_every_record=1`),
    ['--session-wasm-dispatch', '--session-wasm-call-indirect', '--session-wasm-every-record']);
  assert.deepEqual(run(`${quiet}; native_wasm_samples_per_function=64; native_wasm_function_allow=1`), [],
    'a session without a Wasm stream names no sampling policy');
  assert.deepEqual(run(`${quiet}; js_dispatch_left_out=2`), ['--session-js-dispatch-left-out', '2'],
    'sites left out for an older browser reach the session summary');
  for (const [state, passed] of [['on', []], ['browser_unsupported', ['--session-js-dispatch-workers', 'browser-unsupported']],
    ['unknown', ['--session-js-dispatch-workers', 'unknown']]])
    assert.deepEqual(run(`${quiet}; js_dispatch_workers=${state}`), passed, `workers ${state} reach the session summary`);
  // No content budget, media switch or store size is read or passed on.
  for (const removed of [/REB_REQUEST_CONTENT_BUDGET_MIB/, /REB_RESPONSE_BODY_BUDGET_MIB/, /REB_CAPTURE_RESPONSE_MEDIA/,
    /--reb-request-content-budget-bytes/, /--reb-response-body-budget-bytes/, /--reb-capture-response-media/,
    /--max-artifacts/, /--max-manifest-bytes/, /--session-[a-z-]*budget/, /--session-response-media/]) {
    assert.doesNotMatch(launch, removed, `the launcher no longer names ${removed.source}`);
  }
  // The disk reserve is the only bound on stored content; the launcher refuses
  // a reserve the receiver could not read, before anything starts.
  assert.match(launch, /artifact_receiver_arguments\+=\(--disk-reserve-bytes "\$\(\(artifact_disk_reserve_mib \* 1048576\)\)"\)/);
  for (const value of ['abc', '-1', '01', '1.5', '12345678901']) {
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,
      REB_NATIVE_WASM_DISPATCH:'0', REB_NATIVE_WASM_CALL_INDIRECT:'0', REB_ARTIFACT_DISK_RESERVE_MIB: value}, encoding:'utf8'});
    assert.equal(result.status, 2, `${value}: ${result.stderr}`);
    assert.match(result.stderr, /REB_ARTIFACT_DISK_RESERVE_MIB must be a whole number of MiB/);
  }
  // The documents say what the launcher and the start panel actually do.
  const safety = (await read('SAFETY.md')).replace(/\s+/g, ' ');
  for (const phrase of ['mode sets, whole at any length.', 'retain every response body whole, images, audio, video and fonts included',
    '4 GiB unless `REB_ARTIFACT_DISK_RESERVE_MIB` sets another']) {
    assert(safety.includes(phrase), `SAFETY.md says: ${phrase}`);
  }
  for (const removed of ['REB_REQUEST_CONTENT_BUDGET_MIB', 'REB_RESPONSE_BODY_BUDGET_MIB', 'REB_CAPTURE_RESPONSE_MEDIA', 'Capture media and fonts',
    'Request content budget', 'Response body budget']) {
    assert(!safety.includes(removed), `SAFETY.md no longer names ${removed}`);
  }
  console.log('PASS content sessions without limits: the launcher labels request content and no limit, names no removed budget, media switch or store size, and refuses an unreadable disk reserve; the Wasm sampling labels count allowances and filters; SAFETY.md says so');
}

// Complete recording reaches Brave only as the launcher's verified state, never as the setting alone, and only
// beside the request content it needs. A summary names it on and off, and what turning it on costs.
{
  const switches = section('if [[ "${capture_canvas_images}" == 1 ]]; then\n  brave_arguments+=(--reb-capture-canvas-images)',
    'if [[ "${use_system_keychain}" == 0 ]]; then');
  const run = variables => {
    const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); capture_canvas_images=0; capture_request_content=0;
      capture_browser_internal=0; capture_extension_traffic=0; native_debugger=0; recorder_socket_path=/recorder.sock; ${variables}; ${switches}
printf '%s\\n' "${'${brave_arguments[@]-}'}"`], {encoding:'utf8'});
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trimEnd().split('\n').filter(Boolean);
  };
  assert.deepEqual(run('complete_recording_state=off'), []);
  assert.deepEqual(run('capture_request_content=1; complete_recording_state=off; complete_recording=1'), ['--reb-capture-request-content'],
    'the setting alone passes nothing: only a Brave found to define the switch gets it');
  // The recorder's socket goes with the switch and nowhere else: a Brave that has no recorder is given neither.
  // A code cache could hand over bytecode numbered for another recording, so a recording reads none.
  assert.deepEqual(run('capture_request_content=1; complete_recording_state=on'),
    ['--reb-capture-request-content', '--reb-complete-recording', '--reb-recorder-socket=/recorder.sock', '--v8-cache-options=none']);
  // A light recording asks for the same rings with the same switch: the V8 flag says what is written to them.
  assert.deepEqual(run('capture_request_content=1; complete_recording_state=off; light_recording_state=on'),
    ['--reb-capture-request-content', '--reb-complete-recording', '--reb-recorder-socket=/recorder.sock', '--v8-cache-options=none']);
  const summary = section('if [[ "${complete_recording_state}" == on ]]; then\n  echo "Complete recording: on', 'if [[ "${request_stacks_state}" == browser_unsupported ]]');
  const say = (state, embedded, light = 'off', probes = 0) => spawnSync(shell, ['-c', `set -eu; ${section('switch_hint() {', 'echo "Origin Trace live session')}
embedded_session=${embedded}; complete_recording_state=${state}; light_recording_state=${light}; native_wasm_dispatch=${probes}; native_wasm_call_indirect=${probes}; ${summary}`], {encoding:'utf8'});
  const on = say('on', 0);
  assert.equal(on.status, 0, on.stderr);
  assert.match(on.stdout, /Complete recording: on for this session; the page runs much slower, a script can notice that, and a busy page can fill the disk\. Only for a target you own or are authorized to test/);
  assert.match(on.stdout, /^Wasm dispatch sampling: off, because the recording holds every branch\./m);
  assert.match(say('on', 0, 'off', 1).stdout, /^Wasm dispatch sampling: on, as asked, beside the recording$/m);
  const light = say('off', 0, 'on');
  assert.equal(light.status, 0, light.stderr);
  assert.match(light.stdout, /^Light recording: on for this session; it stores the page's outside inputs and not its steps/);
  assert.doesNotMatch(light.stdout, /Complete recording/);
  // A session without the experiment prints what it printed before it existed: not a line about it, and
  // not a key for it on the switches line.
  for (const embedded of [0, 1]) {
    const off = say('off', embedded);
    assert.equal(off.status, 0, off.stderr);
    assert.equal(off.stdout, '', 'the summary says nothing of a complete recording that is off');
  }
  const switchesLine = section('echo "Native switches:', 'echo "Wasm sample budgets:');
  const switchesWith = (state, {light = 'off', workers = 'off'} = {}) => spawnSync(shell, ['-c', `set -e; complete_recording_state=${state}; light_recording_state=${light}; js_dispatch_workers=${workers}; native_debugger=0; ${switchesLine}`], {encoding:'utf8'});
  const switchesOff = switchesWith('off');
  assert.equal(switchesOff.status, 0, switchesOff.stderr);
  assert.match(switchesOff.stdout, /native_debugger=0\n$/);
  assert.doesNotMatch(switchesOff.stdout, /complete_recording/, 'the switches line gains no key while the experiment is off');
  assert.match(switchesWith('on').stdout, / native_debugger=0 complete_recording=1\n$/);
  assert.doesNotMatch(switchesOff.stdout, /js_dispatch_workers/, 'a session without dispatch sites names no worker state');
  assert.match(switchesWith('off', {workers: 'browser_unsupported'}).stdout, / js_dispatch=0 js_dispatch_workers=browser_unsupported js_invocation=/);
  assert.match(switchesWith('off', {light: 'on'}).stdout, / native_debugger=0 light_recording=1\n$/);
  console.log('PASS complete recording reaches Brave only as the launcher\'s verified state, and the summary says what it costs when it is on and nothing when it is off');
}

const adapterDirectory = await mkdtemp(join(tmpdir(), 'reb-native-adapter-'));
try {
  const adapterPath = join(adapterDirectory, 'adapter with spaces.json');
  await writeFile(adapterPath, '{}');
  for (const extra of [
    {REB_NATIVE_WASM_GUEST_ADAPTER:adapterPath},
    {REB_NATIVE_WASM_GUEST_ADAPTER:'relative.json', REB_NATIVE_WASM_DISPATCH:'1'},
    {REB_NATIVE_WASM_GUEST_ADAPTER:join(adapterDirectory,'missing.json'), REB_NATIVE_WASM_DISPATCH:'1'},
    {REB_NATIVE_WASM_GUEST_ADAPTER:adapterDirectory, REB_NATIVE_WASM_DISPATCH:'1'},
  ]) {
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'0',...extra}, encoding:'utf8'});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, /REB_NATIVE_WASM_GUEST_ADAPTER/);
  }
  for (const size of [0,8193]) {
    await writeFile(adapterPath, Buffer.alloc(size,32));
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'1',REB_NATIVE_WASM_GUEST_ADAPTER:adapterPath},encoding:'utf8'});
    assert.equal(result.status,2,result.stderr);
    assert.match(result.stderr,/between 1 and 8192/);
  }
  // The analyzer checks the recipe before any helper starts; the launch flags
  // pass whatever file it prepared as a single argument.
  await writeFile(adapterPath,'{}');
  const result = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=1; native_wasm_dispatch=1; native_wasm_call_indirect=0; native_guest_adapter="$TEST_ADAPTER"; ${flagsCode}
    printf '%s\\n' "${'${brave_arguments[@]-}'}"`],{env:{...process.env,TEST_ADAPTER:adapterPath},encoding:'utf8'});
  assert.equal(result.status,0,result.stderr);
  assert.deepEqual(result.stdout.trimEnd().split('\n'), ['--js-flags=--reb-ignore-debugger-statements --reb-wasm-br-table-dispatch --reb-wasm-guest-capture','--reb-wasm-guest-adapter='+adapterPath]);
} finally {await rm(adapterDirectory,{recursive:true,force:true});}
console.log('PASS native guest adapter opt-in, bounded file preflight and quoted path propagation');

const sitesDirectory = await mkdtemp(join(tmpdir(), 'reb-native-js-sites-'));
try {
  const sitesPath = join(sitesDirectory, 'js sites.json');
  await writeFile(sitesPath, '{}');
  for (const extra of [
    {REB_NATIVE_JS_DISPATCH_SITES:sitesPath, REB_CAPTURE_CATEGORY_MASK:'1'},
    {REB_NATIVE_JS_DISPATCH_SITES:'relative.json'},
    {REB_NATIVE_JS_DISPATCH_SITES:join(sitesDirectory,'missing.json')},
    {REB_NATIVE_JS_DISPATCH_SITES:sitesDirectory},
  ]) {
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'0',...extra}, encoding:'utf8'});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, /REB_NATIVE_JS_DISPATCH_SITES/);
  }
  for (const size of [0,131073]) {
    await writeFile(sitesPath, Buffer.alloc(size,32));
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'0',REB_NATIVE_JS_DISPATCH_SITES:sitesPath},encoding:'utf8'});
    assert.equal(result.status,2,result.stderr);
    assert.match(result.stderr,/between 1 and 131072/);
  }
  // Native browser code owns canonical site-file validation; the shell gates
  // the opt-in and file bounds and passes the path as one argument.
  await writeFile(sitesPath,'{}');
  for (const [quiet, expected] of [[0, '--js-flags=--reb-js-dispatch-capture'],
                                   [1, '--js-flags=--reb-ignore-debugger-statements --reb-js-dispatch-capture']]) {
    const result = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=${quiet}; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; native_js_dispatch_sites="$TEST_SITES"; ${flagsCode}
      printf '%s\\n' "${'${brave_arguments[@]-}'}"`],{env:{...process.env,TEST_SITES:sitesPath},encoding:'utf8'});
    assert.equal(result.status,0,result.stderr);
    assert.deepEqual(result.stdout.trimEnd().split('\n'), [expected, '--reb-js-dispatch-sites='+sitesPath]);
  }
  const combined = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=1; native_wasm_dispatch=1; native_wasm_call_indirect=0; native_guest_adapter="$TEST_SITES"; native_js_dispatch_sites="$TEST_SITES"; ${flagsCode}
    printf '%s\\n' "${'${brave_arguments[@]-}'}"`],{env:{...process.env,TEST_SITES:sitesPath},encoding:'utf8'});
  assert.equal(combined.status,0,combined.stderr);
  assert.deepEqual(combined.stdout.trimEnd().split('\n'), [
    '--js-flags=--reb-ignore-debugger-statements --reb-wasm-br-table-dispatch --reb-wasm-guest-capture --reb-js-dispatch-capture',
    '--reb-wasm-guest-adapter='+sitesPath, '--reb-js-dispatch-sites='+sitesPath]);
} finally {await rm(sitesDirectory,{recursive:true,force:true});}
console.log('PASS native JS dispatch sites opt-in, VM-category gate, bounded file preflight and single js-flags merge');

// A complete recording turns V8's own stream writer on for every isolate and
// asks V8 to hash the text a code cache is checked against (so a script that
// ran from a cache ran the text its record digests); a normal session passes
// neither flag, and both merge into the one --js-flags.
for (const [recording, quiet, expected] of [
  [0, 0, []],
  [1, 0, ['--js-flags=--reb-recording --code-cache-source-hash-sha256']],
  [1, 1, ['--js-flags=--reb-ignore-debugger-statements --reb-recording --code-cache-source-hash-sha256']],
]) {
  const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); native_quiet_mode=${quiet}; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; complete_recording=${recording}; ${flagsCode}
printf '%s\\n' "${'${brave_arguments[@]-}'}"`], {encoding:'utf8'});
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trimEnd().split('\n').filter(Boolean), expected);
}
console.log('PASS complete recording adds --reb-recording and the source hash flag only when it is on, inside the single js-flags');

const invocationDirectory = await mkdtemp(join(tmpdir(), 'reb-native-js-invocation-'));
try {
  const invocationPath = join(invocationDirectory, 'invocation sites.json');
  await writeFile(invocationPath, '{}');
  for (const [extra, message] of [
    [{REB_NATIVE_JS_INVOCATION_SITES:invocationPath, REB_CAPTURE_CATEGORY_MASK:'1'}, /REB_NATIVE_JS_INVOCATION_SITES requires the VM/],
    [{REB_NATIVE_JS_INVOCATION_SITES:'relative.json'}, /REB_NATIVE_JS_INVOCATION_SITES must name/],
    [{REB_NATIVE_JS_INVOCATION_SITES:invocationDirectory}, /REB_NATIVE_JS_INVOCATION_SITES must name/],
    // Digests are sensitive and exist only for an armed invocation session.
    [{REB_NATIVE_JS_INVOCATION_DIGESTS:'1'}, /REB_NATIVE_JS_INVOCATION_DIGESTS=1 requires REB_NATIVE_JS_INVOCATION_SITES/],
    [{REB_NATIVE_JS_INVOCATION_SITES:invocationPath, REB_NATIVE_JS_INVOCATION_DIGESTS:'yes'}, /REB_NATIVE_JS_INVOCATION_DIGESTS must be 0 or 1/],
  ]) {
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'0',...extra}, encoding:'utf8'});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, message);
  }
  for (const size of [0, 131073]) {
    await writeFile(invocationPath, Buffer.alloc(size, 32));
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,REB_NATIVE_WASM_DISPATCH:'0',REB_NATIVE_JS_INVOCATION_SITES:invocationPath},encoding:'utf8'});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, /between 1 and 131072/);
  }
  await writeFile(invocationPath, '{}');
  for (const [digests, tail] of [[0, []], [1, ['--reb-js-invocation-digests']]]) {
    const result = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=0; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; native_js_invocation_sites="$TEST_SITES"; native_js_invocation_digests=${digests}; ${flagsCode}
      printf '%s\\n' "${'${brave_arguments[@]-}'}"`],{env:{...process.env,TEST_SITES:invocationPath},encoding:'utf8'});
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(result.stdout.trimEnd().split('\n'),
      ['--js-flags=--reb-js-invocation-capture', '--reb-js-invocation-sites=' + invocationPath, ...tail]);
  }
  const both = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=1; native_wasm_dispatch=1; native_wasm_call_indirect=0; native_guest_adapter=""; native_js_dispatch_sites="$TEST_SITES"; native_js_invocation_sites="$TEST_SITES"; ${flagsCode}
    printf '%s\\n' "${'${brave_arguments[@]-}'}"`],{env:{...process.env,TEST_SITES:invocationPath},encoding:'utf8'});
  assert.equal(both.status, 0, both.stderr);
  assert.deepEqual(both.stdout.trimEnd().split('\n'), [
    '--js-flags=--reb-ignore-debugger-statements --reb-wasm-br-table-dispatch --reb-js-dispatch-capture --reb-js-invocation-capture',
    '--reb-js-dispatch-sites=' + invocationPath, '--reb-js-invocation-sites=' + invocationPath]);
} finally {await rm(invocationDirectory,{recursive:true,force:true});}
console.log('PASS native JS invocation sites opt-in, VM-category gate, sensitive digest dependency, bounded file preflight and single js-flags merge');
{
  const stacks = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=1; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; native_request_stacks=1; ${flagsCode}
    printf '%s' "${'${brave_arguments[*]-}'}"`],{encoding:'utf8'});
  assert.equal(stacks.status, 0, stacks.stderr);
  assert.equal(stacks.stdout, '--js-flags=--reb-ignore-debugger-statements --reb-request-stacks');
  const promises = spawnSync(shell,['-c',`set -eu; brave_arguments=(); native_quiet_mode=1; native_wasm_dispatch=0; native_wasm_call_indirect=0; native_guest_adapter=""; native_request_stacks=1; native_promise_stacks=1; ${flagsCode}
    printf '%s' "${'${brave_arguments[*]-}'}"`],{encoding:'utf8'});
  assert.equal(promises.status, 0, promises.stderr);
  assert.equal(promises.stdout, '--js-flags=--reb-ignore-debugger-statements --reb-request-stacks --reb-promise-stacks');
  for (const [options, message] of [[{REB_NATIVE_REQUEST_STACKS:'2'}, /must be 0 or 1/],
    [{REB_NATIVE_REQUEST_STACKS:'1', REB_CAPTURE_CATEGORY_MASK:'256'}, /Network and Artifact/],
    [{REB_NATIVE_PROMISE_STACKS:'2'}, /REB_NATIVE_PROMISE_STACKS must be 0 or 1/],
    [{REB_NATIVE_PROMISE_STACKS:'1', REB_NATIVE_REQUEST_STACKS:'0'}, /requires REB_NATIVE_REQUEST_STACKS=1/]]) {
    const result = spawnSync(shell, [join(root,'scripts/run-live-session.sh')], {env:{...process.env,
      REB_NATIVE_WASM_DISPATCH:'0', REB_NATIVE_WASM_CALL_INDIRECT:'0', ...options}, encoding:'utf8'});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, message);
  }
  console.log('PASS native request and promise stacks opt-in, Network and Artifact gate, promise stacks dependency and js-flags merge');
}

// A session started as another ends waits for that session's Brave to close
// instead of refusing the profile it still holds. The holder is a stand-in
// whose command line names the profile, as a running Brave's does; the shell
// starts it so the shell, not this check, reaps it when it exits. Until perl
// replaces the forked shell, that command line is the shell's and names no
// profile, so the launch code runs only once it names one, as a Brave that is
// already running does. The closing one outlives a slow first look by a second
// and still ends well inside the release wait.
{
  const holderCode = section('# A stopped launcher must not leave children behind', '# The project V8 flags');
  const quick = holderCode.replace('profile_release_wait_seconds=10', 'profile_release_wait_seconds=4');
  assert.notEqual(quick, holderCode, 'The release wait is a named bound');
  const profiles = await realpath(await mkdtemp(join(tmpdir(), 'reb-profile-holder-')));
  try {
    const run = async (kind, hold) => {
      const profile = join(profiles, `${kind}-${hold}`);
      await mkdir(profile);
      const names = hold === 'neighbour' ? '$1-2' : '$1';
      const holder = hold === 'none' ? 'holder=""' :
        `perl -e 'sleep shift' ${hold === 'closing' ? 2 : 30} "--user-data-dir=${names}" --no-first-run & holder=$!; ln -s "test-host-$holder" "$1/SingletonLock"
waited=0; until /bin/ps -ww -o command= -p "$holder" | grep -q -F -e "--user-data-dir=${names} "; do
  ((waited++ < 500)) || { echo "The stand-in holder never ran"; exit 3; }; sleep 0.01; done`;
      return spawnSync(shell, ['-c', `set -eu; fail_live_session() { shift; printf '%s' "$*"; exit 2; }
trap '[[ -z "$holder" ]] || kill "$holder" 2>/dev/null || true' EXIT
embedded_session=0; profile_kind=${kind}; profile_path="$1"; ${holder}
${quick}echo started`, 'holder', profile], {encoding:'utf8'});
    };
    const closing = await run('research', 'closing');
    assert.equal(closing.status, 0, closing.stdout + closing.stderr);
    assert.match(closing.stdout, /^Waiting for the Brave that holds .*research-closing \(PID \d+\) to close\.\nstarted\n$/);
    const held = await run('research', 'held');
    assert.equal(held.status, 2, held.stdout + held.stderr);
    assert.match(held.stdout, /^Waiting for the Brave that holds .*\nThe browser profile .*research-held is in use by a running Brave \(PID \d+\), so this session could not open it\..*Fresh profile in New Live Session…/s);
    // The PID a crash left in the lock can be another Brave's by now, and the
    // name of its profile can begin with this one's.
    for (const [kind, hold] of [['research', 'none'], ['research', 'neighbour'], ['fresh', 'held']]) {
      const result = await run(kind, hold);
      assert.equal(result.status, 0, result.stdout + result.stderr);
      assert.equal(result.stdout, 'started\n', `${kind} ${hold}`);
    }
  } finally {
    await rm(profiles, {recursive:true, force:true});
  }
  console.log('PASS held profile: a closing holder is waited out, a held one is refused, one of a profile whose name begins alike holds nothing, a fresh profile is never checked');
}

// A fresh profile saves a page's downloads in the session's own folder and asks
// nothing, because Brave's question is a sheet of macOS that holds the window.
// The path is captured text of the machine, so it is escaped as JSON. A profile
// somebody else owns keeps its settings, and so does one that already has some.
{
  const code = section('# Brave asks where to save every download', 'readonly wasm_budget_reset_file=');
  const root = await realpath(await mkdtemp(join(tmpdir(), 'reb-downloads-')));
  try {
    const prepare = async (kind, name, settings) => {
      const session = `${root}/${name}`;
      const profile = join(session, 'brave-profile');
      const preferences = join(profile, 'Default', 'Preferences');
      await mkdir(settings === undefined ? profile : join(profile, 'Default'), {recursive:true});
      if (settings !== undefined) await writeFile(preferences, settings);
      const result = spawnSync(shell, ['-c', `set -euo pipefail; profile_kind=${kind}
session_directory="$1"; profile_path="$1/brave-profile"
${code}`, 'downloads', session], {encoding:'utf8'});
      assert.equal(result.status, 0, result.stderr);
      return {session, preferences, text: await readFile(preferences, 'utf8').catch(() => null)};
    };
    const fresh = await prepare('fresh', 'a "quoted" \\ folder');
    const downloads = join(fresh.session, 'downloads');
    assert.deepEqual(JSON.parse(fresh.text), {
      download: {default_directory: downloads, prompt_for_download: false},
      download_bubble: {partial_view_enabled: false}});
    assert.equal((await stat(downloads)).mode & 0o777, 0o700, 'Only the user reads what a page sent');
    assert.equal((await stat(fresh.preferences)).mode & 0o777, 0o600);
    assert.equal((await prepare('fresh', 'used', '{"kept":1}')).text, '{"kept":1}');
    // Chromium leaves every download under its temporary name in such a folder.
    const indirect = await prepare('fresh', 'used/../indirect');
    assert.equal(JSON.parse(indirect.text).download.default_directory, join(root, 'indirect', 'downloads'));
    // Chromium takes a folder that is not absolute for none, and saves into the
    // user's own Downloads folder.
    const rootCode = section('named_path() {', '# What outlives a session belongs');
    for (const [given, wanted] of [['a "quoted" folder', join(root, 'a "quoted" folder')], [root, root],
      ['~/kept/', join(root, 'kept')], ['', '/repository/build/sessions/live']]) {
      const result = spawnSync(shell, ['-c', `set -euo pipefail; repository_root=/repository
${rootCode}
printf '%s' "${'${live_session_root}'}"`], {cwd:root, encoding:'utf8', env:{...process.env, HOME:root, REB_LIVE_SESSION_ROOT:given}});
      assert.equal(result.stdout, wanted, result.stderr);
    }
    for (const kind of ['research', 'explicit']) {
      const other = await prepare(kind, kind);
      assert.equal(other.text, null, `A ${kind} profile keeps its own download settings`);
      await assert.rejects(stat(join(other.session, 'downloads')), {code:'ENOENT'});
    }
  } finally {
    await rm(root, {recursive:true, force:true});
  }
  console.log('PASS downloads: a fresh profile saves into the session folder without asking, a relative folder is made absolute, any other profile is left alone');
}

// The pausing debugger is an experiment a session must ask for. Only
// REB_NATIVE_DEBUGGER=1 makes the private socket directory, hands the backend
// its socket and gives Brave the switch; cleanup removes the socket and the
// directory. The three launcher pieces run as they are written.
{
  const directoryCode = section('# This argument is the only way the backend learns the socket;',
    'readonly native_debugger_directory native_debugger_socket');
  const switchCode = section('# The renderer receives the switch without its value;', 'if [[ "${use_system_keychain}"');
  const cleanupCode = section('  if [[ -n "${native_debugger_directory}" && -d "${native_debugger_directory}" ]]; then',
    '  if [[ "${embedded_session}" == 1');
  const sessionId = `check-native-debugger-${process.pid}`;
  const made = [];
  try {
    for (const value of ['0', '1']) {
      const started = spawnSync(shell, ['-c', `set -eu; fail_live_session() { shift; printf '%s' "$*" >&2; exit 2; }
native_debugger=${value}; session_id=${sessionId}; ui_arguments=(--ui-directory ui); brave_arguments=(--first-run)
native_debugger_directory=""; native_debugger_socket=""
${directoryCode}
${switchCode}
printf '%s\\n' "\${ui_arguments[*]}" "\${brave_arguments[*]}" "\${native_debugger_directory}" "\${native_debugger_socket}"`],
        {encoding:'utf8'});
      assert.equal(started.status, 0, started.stderr);
      const [ui, brave, directory, socket] = started.stdout.split('\n');
      if (directory) made.push(directory);
      if (value === '0') {
        assert.equal(ui, '--ui-directory ui', 'without the experiment the backend gets no debugger socket');
        assert.equal(brave, '--first-run', 'without the experiment Brave gets no debugger switch');
        assert.equal(directory, '', 'without the experiment no socket directory is made');
        assert.equal(socket, '');
        continue;
      }
      assert.match(directory, new RegExp(`^/tmp/origin-trace-\\d+-${sessionId}-debugger\\.[A-Za-z0-9]+$`));
      assert.equal(socket, `${directory}/socket`);
      assert.equal(ui, `--ui-directory ui --native-debugger-socket ${socket}`);
      assert.equal(brave, `--first-run --reb-native-debugger=${socket}`);
      assert.equal((await stat(directory)).mode & 0o777, 0o700, 'the socket directory is private to the user');
      await writeFile(socket, '');
      const cleaned = spawnSync(shell, ['-c', `set -eu
native_debugger_directory="$1"; native_debugger_socket="$2"
${cleanupCode}`, 'cleanup', directory, socket], {encoding:'utf8'});
      assert.equal(cleaned.status, 0, cleaned.stderr);
      await assert.rejects(access(directory), {code:'ENOENT'}, 'cleanup removes the socket and its directory');
    }
    const refused = spawnSync(shell, [join(root, 'scripts/run-live-session.sh')],
      {env:{...process.env, REB_NATIVE_DEBUGGER:'yes'}, encoding:'utf8'});
    assert.equal(refused.status, 2, refused.stderr);
    assert.match(refused.stderr, /REB_NATIVE_DEBUGGER must be 0 or 1/);
  } finally {
    await Promise.all(made.map(directory => rm(directory, {recursive:true, force:true})));
  }
  console.log('PASS pausing debugger: only REB_NATIVE_DEBUGGER=1 makes the private socket directory, the backend argument and the Brave switch; cleanup removes them');
}

// An app session's summary says which start panel option turns a switch on;
// make live's names the environment setting.
{
  const hintCode = section('# How the summary says to turn a switch on', 'echo "Origin Trace live session');
  const hint = embedded => spawnSync(shell, ['-c', `set -eu; embedded_session=${embedded}; ${hintCode}
printf '%s\\n' "$(switch_hint 'Extension traffic' REB_CAPTURE_EXTENSION_TRAFFIC=1)"`], {encoding:'utf8'}).stdout;
  assert.equal(hint(1), 'turn on Extension traffic in New Live Session… Advanced options\n');
  assert.equal(hint(0), 'set REB_CAPTURE_EXTENSION_TRAFFIC=1\n');
  const summary = section('echo "Origin Trace live session', 'echo "Capture transport:');
  for (const name of ['REB_CAPTURE_CANVAS_IMAGES', 'REB_CAPTURE_BROWSER_INTERNAL', 'REB_CAPTURE_EXTENSION_TRAFFIC', 'REB_CONSOLE_DOCUMENT_START']) {
    assert.doesNotMatch(summary, new RegExp(`set ${name}=`), `${name} is named through switch_hint`);
    assert.match(summary, new RegExp(`\\$\\(switch_hint '[^']+' ${name}=1\\)`), name);
  }
  // Request content is the capture mode in the app, not an Advanced option.
  const contentCode = section('if [[ "${capture_request_content}" == 1 ]]; then\n  echo "Request content capture:',
    'if [[ "${capture_browser_internal}" == 1 ]]');
  const content = (requestContent, mask, embedded) => spawnSync(shell, ['-c',
    `set -eu; capture_request_content=${requestContent}; category_mask=${mask}; embedded_session=${embedded}; ${contentCode}`],
    {encoding:'utf8'}).stdout;
  const disabled = 'Request content capture: disabled; hosts and body length, type and digest only. ';
  assert.equal(content(0, 4095, 1), `${disabled}Choose Content in New Live Session… to retain paths, request bodies and response bodies\n`);
  assert.equal(content(0, 4095, 0), `${disabled}Set REB_CAPTURE_REQUEST_CONTENT=1 to retain paths, request bodies and response bodies\n`);
  for (const embedded of [0, 1]) {
    assert.equal(content(0, 1024, embedded), 'Request content capture: disabled; the category mask has no Network and Artifact bits (1280), '
      + 'so hosts and body length, type and digest only\n', `mask 1024, embedded ${embedded}`);
    assert.match(content(1, 4095, embedded), /^Request content capture: enabled .*, whole\nResponse body capture: enabled .*, whole\n$/);
  }
  console.log('PASS session summary hints name the start panel option in an app session and the environment setting for make live');
}

// V8 ignores an unknown --js-flags entry and every later one, so the real
// launcher must refuse a Brave build whose loaded V8 lacks a requested flag
// before any helper or browser starts. Synthetic bundles and recording helpers
// only; every path below is physical so it matches the launcher's resolution.
const preflight = await realpath(await mkdtemp(join(tmpdir(), 'reb-v8-flag-preflight-')));
let holder;
try {
  const quote = value => `'${value.replaceAll("'", "'\\''")}'`;
  const at = name => join(preflight, name);
  const receipts = at('receipts');
  const prepared = at('prepared');
  const scans = at('scans');
  const started = at('started');
  const finished = at('finished');
  const mode = {fail: at('mode-fail'), hold: at('mode-hold'), slow: at('mode-slow'), holdWait: at('mode-hold-wait')};
  const bin = at('bin');
  await mkdir(bin);
  // Record every grep the launcher runs. A flag scan can be forced to fail with
  // status 2, park until it is stopped, or finish late. Only scans that name
  // the hold file's text park, every scan when it is empty. Scans drop the
  // launcher's pipes so a leaked reader cannot hold this check's output open.
  const systemGrep = execFileSync('sh', ['-c', 'command -v grep'], {encoding:'utf8'}).trim();
  await writeFile(join(bin, 'grep'), `#!/bin/sh
printf '%s\\n' "$*" >> ${quote(scans)}
case "$*" in
  *' -e reb_'*)
    exec >/dev/null 2>&1
    if [ -f ${quote(mode.fail)} ]; then exit 2; fi
    if [ -f ${quote(mode.hold)} ]; then
      held="$(cat ${quote(mode.hold)})"
      case "$*" in *"$held"*) printf '%s\\n' "$$" >> ${quote(started)}; exec sleep 30 ;; esac
    fi
    if [ -f ${quote(mode.slow)} ]; then case "$*" in *reb_ignore_debugger_statements*) ;; *) sleep 1 ;; esac; fi
    ${quote(systemGrep)} "$@"
    status=$?
    printf '%s\\n' "$*" >> ${quote(finished)}
    exit $status ;;
esac
exec ${quote(systemGrep)} "$@"
`, {mode:0o755});
  // The sleep of the held profile's release wait can park until it is stopped.
  await writeFile(join(bin, 'sleep'), `#!/bin/sh
if [ "$*" = 0.2 ] && [ -f ${quote(mode.holdWait)} ]; then
  exec >/dev/null 2>&1
  printf '%s\\n' "$$" >> ${quote(started)}
  exec /bin/sleep 30
fi
exec /bin/sleep "$@"
`, {mode:0o755});
  const recorder = role => `#!/bin/sh\nprintf '%s\\n' ${quote(role)} >> ${quote(receipts)}\nexit 3\n`;
  const helpers = {};
  for (const [variable, role] of [['REB_BROKER_BINARY','broker'], ['REB_ARTIFACT_RECEIVER_BINARY','receiver'],
    ['REB_DECODER_BINARY','decoder'],
    ['REB_RECORDER_BINARY','recorder'], ['REB_RECORDING_VERIFY_BINARY','recording-verify'],
    ['REB_ORIGIN_TRACE_BACKEND','backend'], ['REB_VM_ANALYZER','analyzer']]) {
    helpers[variable] = join(bin, role);
    await writeFile(helpers[variable], recorder(role), {mode:0o755});
  }
  // The analyzer prepares the native probe files during the preflight, as the
  // real one does: a good file becomes the copy Brave reads, a bad one its cause.
  // It also locks the profile for the launch, which here is always alone on it.
  await writeFile(helpers.REB_VM_ANALYZER, `#!/bin/sh
if [ "$1" = --lock-descriptor ]; then exit 0; fi
if [ "$1" = --prepare ]; then
  printf '%s\\n' "$*" >> ${quote(prepared)}
  if ${quote(systemGrep)} -q broken "$4"; then echo 'is not valid at /sites/0: a broken rule' >&2; exit 1; fi
  if [ "$2" = js-dispatch-call-sites ]; then
    if ! ${quote(systemGrep)} -q '"shape":"switch"' "$4"; then echo 'names no switch or indexed-call site' >&2; exit 1; fi
    printf '{"calls only":1}' > "$6"; exit 0
  fi
  tr -d ' \\n' < "$4" > "$6"; exit 0
fi
${recorder('analyzer').split('\n').slice(1).join('\n')}`, {mode:0o755});
  const allNames = ['reb_ignore_debugger_statements', 'reb_wasm_br_table_dispatch',
    'reb_wasm_call_indirect_dispatch', 'reb_wasm_guest_capture', 'reb_js_dispatch_capture'];
  // V8's flag table keeps each name as a NUL-terminated string among unrelated
  // bytes. A component framework names its re-exported library near the start.
  // As in a real Mach-O, a newline byte and more than a pipe buffer of other
  // bytes follow, so a probe that stops reading at the marker breaks its pipe.
  const image = ({names = [], marker = null} = {}) => Buffer.concat([Buffer.alloc(64, 0xcf),
    Buffer.from(marker ? `\0${marker}\0\n` : ''), Buffer.alloc(marker ? 1 << 20 : 4096, 0xfa),
    ...names.map(name => Buffer.from(`\0${name}\0`)), Buffer.alloc(4096, 0xfa)]);
  const appName = 'Brave Browser Development';
  const version = '151.1.95.0';
  let fixtures = 0;
  // Like the real executable, the stand-in names the framework version it loads.
  // A newer version can sit beside it as Versions/Current without being loaded.
  const braveApp = async ({framework = [], marker = null, libv8 = null, chromeDll = null, other = null, frameworks = true,
    loads = version, newer = null} = {}) => {
    const output = at(`output ${fixtures++}`);
    const bundle = join(output, `${appName}.app`);
    const executable = join(bundle, 'Contents/MacOS', appName);
    const frameworkDirectory = join(bundle, 'Contents/Frameworks', `${appName} Framework.framework`);
    await mkdir(dirname(executable), {recursive:true});
    await writeFile(executable, `${recorder('brave')}# ../Frameworks/${appName} Framework.framework/Versions/${loads}/${appName} Framework\n`, {mode:0o755});
    if (frameworks) {
      // Mirror the real versioned framework and its symlinks.
      await mkdir(join(frameworkDirectory, 'Versions', version), {recursive:true});
      await writeFile(join(frameworkDirectory, 'Versions', version, `${appName} Framework`), image({names:framework, marker}));
      if (newer) {
        await mkdir(join(frameworkDirectory, 'Versions/152.1.96.0'), {recursive:true});
        await writeFile(join(frameworkDirectory, 'Versions/152.1.96.0', `${appName} Framework`), image({names:newer}));
      }
      await symlink(newer ? '152.1.96.0' : version, join(frameworkDirectory, 'Versions/Current'));
      await symlink(`Versions/Current/${appName} Framework`, join(frameworkDirectory, `${appName} Framework`));
    }
    if (other) {
      // A framework the Chromium loader never opens.
      await mkdir(join(bundle, 'Contents/Frameworks/Other.framework'), {recursive:true});
      await writeFile(join(bundle, 'Contents/Frameworks/Other.framework/Other'), image({names:other}));
    }
    if (libv8) await writeFile(join(output, 'libv8.dylib'), image({names:libv8}));
    if (chromeDll) await writeFile(join(output, 'libchrome_dll.dylib'), image({names:chromeDll}));
    return {executable, output, bundle, libv8: join(output, 'libv8.dylib'),
      framework: join(frameworkDirectory, 'Versions', version, `${appName} Framework`)};
  };
  const adapterPath = at('adapter.json');
  const sitesPath = at('sites.json');
  await writeFile(adapterPath, '{}');
  await writeFile(sitesPath, '{}');
  const packaged = ['--reb-ignore-debugger-statements', '--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch'];
  const every = [...packaged, '--reb-wasm-guest-capture', '--reb-js-dispatch-capture'];
  const switches = {
    none: {},
    packaged: {REB_NATIVE_QUIET_MODE:'1', REB_NATIVE_WASM_DISPATCH:'1', REB_NATIVE_WASM_CALL_INDIRECT:'1'},
    every: {REB_NATIVE_QUIET_MODE:'1', REB_NATIVE_WASM_DISPATCH:'1', REB_NATIVE_WASM_CALL_INDIRECT:'1',
      REB_NATIVE_WASM_GUEST_ADAPTER:adapterPath, REB_NATIVE_JS_DISPATCH_SITES:sitesPath},
  };
  const settings = {
    '--reb-ignore-debugger-statements': ['REB_NATIVE_QUIET_MODE=1', 'REB_NATIVE_QUIET_MODE=0'],
    '--reb-wasm-br-table-dispatch': ['REB_NATIVE_WASM_DISPATCH=1', 'REB_NATIVE_WASM_DISPATCH=0'],
    '--reb-wasm-call-indirect-dispatch': ['REB_NATIVE_WASM_CALL_INDIRECT=1', 'REB_NATIVE_WASM_CALL_INDIRECT=0'],
    '--reb-wasm-guest-capture': ['REB_NATIVE_WASM_GUEST_ADAPTER', 'unset REB_NATIVE_WASM_GUEST_ADAPTER'],
    '--reb-js-dispatch-capture': ['REB_NATIVE_JS_DISPATCH_SITES', 'unset REB_NATIVE_JS_DISPATCH_SITES'],
    '--reb-js-invocation-capture': ['REB_NATIVE_JS_INVOCATION_SITES', 'unset REB_NATIVE_JS_INVOCATION_SITES'],
    '--reb-request-stacks': ['REB_NATIVE_REQUEST_STACKS=1', 'REB_NATIVE_REQUEST_STACKS=0'],
    '--reb-recording': ['REB_COMPLETE_RECORDING=1', 'REB_COMPLETE_RECORDING=0'],
    '--code-cache-source-hash-sha256': ['REB_COMPLETE_RECORDING=1', 'REB_COMPLETE_RECORDING=0'],
  };
  const prefix = 'REB_LIVE_SESSION_FAILURE: ';
  const optOuts = flags => flags.map(flag => settings[flag][1]).join(', ');
  const undefinedCause = (executable, file, flags) => `${prefix}Brave at ${executable} does not define the requested ` +
    `V8 ${flags.length === 1 ? 'flag' : 'flags'} ${flags.map(flag => `${flag} (from ${settings[flag][0]})`).join(', ')} ` +
    `in ${file}. V8 would stop at ${flags.length === 1 ? 'it' : 'the first of them'} and ignore every later --js-flags ` +
    'entry, so that evidence would be silently missing. Use the Brave Browser Development build released with this ' +
    `Origin Trace, or rebuild Brave from this checkout, or turn that capture off with ${optOuts(flags)}.`;
  const locateCause = (executable, flags) => `${prefix}Cannot locate the V8 library of Brave at ${executable}, so its ` +
    'native V8 flags cannot be checked. Set REB_BRAVE_BINARY to <App>.app/Contents/MacOS/<executable> inside a ' +
    'complete Brave build, not a wrapper script or an app copied away from its build output, or turn that capture ' +
    `off with ${optOuts(flags)}.`;
  const inspectCause = (executable, file) => `${prefix}Could not inspect ${file}, the V8 library of Brave at ` +
    `${executable}, for the requested native V8 flags. Check that the file is readable.`;
  const lines = async file => {
    try { return (await readFile(file, 'utf8')).trimEnd().split('\n').filter(Boolean); }
    catch (error) { if (error.code === 'ENOENT') return []; throw error; }
  };
  const launchEnvironment = (executable, requested) => ({...process.env, ...helpers,
    PATH:`${bin}:${process.env.PATH}`, REB_BRAVE_BINARY:executable, REB_EMBEDDED_SESSION:'0', REB_ORIGIN_TRACE_APP:preflight,
    REB_LIVE_SESSION_ROOT:at('sessions'), REB_API_COLLECTION_STORE:at('collection.json'),
    REB_LOCAL_ANALYST_STORE:at('analyst.json'), REB_ACTIVE_ENDPOINT_FILE:at('active.endpoint'),
    REB_CAPTURE_CATEGORY_MASK:'4095', REB_NATIVE_QUIET_MODE:'0', REB_NATIVE_WASM_DISPATCH:'0',
    REB_NATIVE_WASM_CALL_INDIRECT:'0', REB_NATIVE_WASM_GUEST_ADAPTER:'', REB_NATIVE_JS_DISPATCH_SITES:'',
    REB_NATIVE_JS_INVOCATION_SITES:'', REB_NATIVE_JS_INVOCATION_DIGESTS:'0', REB_NATIVE_REQUEST_STACKS:'0', ...requested});
  const clearReceipts = () => Promise.all([receipts, prepared, scans, started, finished].map(file => rm(file, {force:true})));
  const launchWith = async (executable, requested, cwd) => {
    await clearReceipts();
    const result = spawnSync(shell, [join(root, 'scripts/run-live-session.sh')],
      {cwd, encoding:'utf8', env:launchEnvironment(executable, requested)});
    const allScans = await lines(scans);
    return {...result, receipts: await lines(receipts), finished: await lines(finished), allScans,
      scans: allScans.filter(line => / -e (?:reb_|code_cache_source_hash_sha256 )/.test(line))};
  };
  const refused = (result, cause) => {
    assert.equal(result.status, 1, result.stderr);
    assert.deepEqual(result.stderr.trimEnd().split('\n'), [cause], 'A refusal names its cause and leaves nothing to clean up');
    assert.deepEqual(result.receipts, [], 'A refused build must start no helper and no browser');
  };
  // Passing the preflight reaches the first helper, which exits at once. Each
  // requested flag is scanned in exactly one file: the V8 image Brave loads.
  const scanOf = (flag, file) => `-a -q -F -e ${flag.slice(2).replaceAll('-', '_')} ${file}`;
  const accepted = (result, flags, file) => {
    assert.equal(result.status, 1, result.stderr);
    assert.doesNotMatch(result.stderr, /V8 flags|V8 library/);
    assert.match(result.stderr, /REB_LIVE_SESSION_FAILURE: Event broker (?:stopped during startup|socket did not become ready)/);
    assert.deepEqual(result.receipts, ['broker']);
    assert.deepEqual([...result.scans].sort(), flags.map(flag => scanOf(flag, file)).sort());
  };

  // A build from before the dispatch patch: quiet mode exists, dispatch does not.
  // Every missing flag is listed with the setting that requested it.
  const stale = await braveApp({framework: ['reb_ignore_debugger_statements']});
  const staleResult = await launchWith(stale.executable, switches.packaged);
  refused(staleResult, undefinedCause(stale.executable, stale.framework,
    ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']));
  assert.deepEqual([...staleResult.scans].sort(), packaged.map(flag => scanOf(flag, stale.framework)).sort());
  const none = await braveApp();
  refused(await launchWith(none.executable, switches.every), undefinedCause(none.executable, none.framework, every));
  const noJs = await braveApp({framework: allNames.filter(name => name !== 'reb_js_dispatch_capture')});
  refused(await launchWith(noJs.executable, switches.every),
    undefinedCause(noJs.executable, noJs.framework, ['--reb-js-dispatch-capture']));
  // Names elsewhere in or beside the bundle are not what Brave loads.
  const decoyFramework = await braveApp({framework: ['reb_ignore_debugger_statements'], other: allNames});
  refused(await launchWith(decoyFramework.executable, switches.packaged), undefinedCause(decoyFramework.executable,
    decoyFramework.framework, ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']));
  const strayLibrary = await braveApp({framework: ['reb_ignore_debugger_statements'], libv8: allNames});
  refused(await launchWith(strayLibrary.executable, switches.packaged), undefinedCause(strayLibrary.executable,
    strayLibrary.framework, ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']));
  // Versions/Current points at a complete newer framework, but the executable
  // loads the stale version compiled into it.
  const mixed = await braveApp({framework: ['reb_ignore_debugger_statements'], newer: allNames});
  refused(await launchWith(mixed.executable, switches.packaged), undefinedCause(mixed.executable,
    mixed.framework, ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']));
  console.log('PASS a Brave whose loaded V8 lacks requested flags is refused before any helper or browser, listing each flag and its setting');

  // The packaged app's saved invocation sites ask for invocation capture only
  // if this Brave defines it. A build without it starts without the sites;
  // explicit sites, and every other flag, keep the strict refusal.
  const savedSites = {...switches.packaged, REB_NATIVE_JS_INVOCATION_SITES:sitesPath, REB_NATIVE_JS_INVOCATION_DIGESTS:'1'};
  const preInvocation = await braveApp({framework: allNames});
  const tolerated = await launchWith(preInvocation.executable, {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'1'});
  accepted(tolerated, [...packaged, '--reb-js-invocation-capture'], preInvocation.framework);
  refused(await launchWith(preInvocation.executable, savedSites),
    undefinedCause(preInvocation.executable, preInvocation.framework, ['--reb-js-invocation-capture']));
  const withInvocation = await braveApp({framework: [...allNames, 'reb_js_invocation_capture']});
  const armedSites = await launchWith(withInvocation.executable, {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'1'});
  accepted(armedSites, [...packaged, '--reb-js-invocation-capture', '--reb-js-invocation-capture'], withInvocation.framework);
  const staleOptional = await launchWith(stale.executable, {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'1'});
  refused(staleOptional, undefinedCause(stale.executable, stale.framework,
    ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']));
  const badSwitch = await launchWith(withInvocation.executable, {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'yes'});
  assert.equal(badSwitch.status, 2);
  assert.match(badSwitch.stderr, /REB_NATIVE_JS_INVOCATION_IF_SUPPORTED must be 0 or 1/);
  console.log('PASS saved invocation sites start without invocation capture on a Brave that lacks it; explicit sites and other flags stay strict');

  // A following session needs a Brave whose invocation flag help says its
  // armed sites are revisable; only then does the launcher write the
  // generation Brave polls. An older Brave keeps the startup sites, and the
  // app's empty slot table, which it would refuse, then arms nothing.
  const revisionText = 'armed sites revisable while running';
  const generations = async () => {
    const found = [];
    const entries = await readdir(at('sessions')).catch(error => {
      if (error.code === 'ENOENT') return [];
      throw error;
    });
    for (const entry of entries) {
      try { found.push(await readFile(join(at('sessions'), entry, 'js-invocation-sites-generation'), 'utf8')); }
      catch (error) { if (error.code !== 'ENOENT') throw error; }
    }
    return found;
  };
  const following = {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'1', REB_NATIVE_JS_INVOCATION_LIVE:'1'};
  const revisable = await braveApp({framework: [...allNames, 'reb_js_invocation_capture', revisionText]});
  await rm(at('sessions'), {recursive:true, force:true});
  const live = await launchWith(revisable.executable, following);
  accepted(live, [...packaged, '--reb-js-invocation-capture', '--reb-js-invocation-capture'], revisable.framework);
  assert(live.allScans.includes(`-a -q -F -e ${revisionText} ${revisable.framework}`), live.allScans.join('\n'));
  assert.deepEqual(await generations(), ['0\n']);
  await rm(at('sessions'), {recursive:true, force:true});
  const fixedSites = await launchWith(withInvocation.executable, following);
  accepted(fixedSites, [...packaged, '--reb-js-invocation-capture', '--reb-js-invocation-capture'], withInvocation.framework);
  assert.deepEqual(await generations(), [], 'a Brave that cannot follow revisions gets no generation');
  const emptyTable = at('empty-slot-table.json');
  await writeFile(emptyTable, '{"sites":[],"version":2}');
  accepted(await launchWith(withInvocation.executable, {...following, REB_NATIVE_JS_INVOCATION_SITES:emptyTable}),
    [...packaged, '--reb-js-invocation-capture'], withInvocation.framework);
  // Without the request, a revisable Brave is not asked for its revision text.
  const notFollowing = await launchWith(revisable.executable, {...savedSites, REB_NATIVE_JS_INVOCATION_IF_SUPPORTED:'1'});
  accepted(notFollowing, [...packaged, '--reb-js-invocation-capture', '--reb-js-invocation-capture'], revisable.framework);
  assert(!notFollowing.allScans.some(line => line.includes(revisionText)));
  for (const [options, message] of [[{...following, REB_NATIVE_JS_INVOCATION_LIVE:'yes'}, /REB_NATIVE_JS_INVOCATION_LIVE must be 0 or 1/],
    [{...switches.packaged, REB_NATIVE_JS_INVOCATION_LIVE:'1'}, /REB_NATIVE_JS_INVOCATION_LIVE=1 requires REB_NATIVE_JS_INVOCATION_SITES/]]) {
    const result = await launchWith(revisable.executable, options);
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, message);
  }
  console.log('PASS a following session writes the revision generation only for a Brave that follows revisions; an empty slot table arms nothing on an older one');

  // The packaged app's request stacks with promise stacks chosen in its start
  // panel: a Brave without promise registration stacks starts with request
  // stacks alone, and one with both arms both. An explicit request stays strict.
  const stackDefaults = {...switches.packaged, REB_NATIVE_REQUEST_STACKS:'1', REB_NATIVE_PROMISE_STACKS:'1',
    REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED:'1'};
  const prePromise = await braveApp({framework: [...allNames, 'reb_request_stacks']});
  accepted(await launchWith(prePromise.executable, stackDefaults),
    [...packaged, '--reb-request-stacks', '--reb-request-stacks', '--reb-promise-stacks'], prePromise.framework);
  const withPromise = await braveApp({framework: [...allNames, 'reb_request_stacks', 'reb_promise_stacks']});
  accepted(await launchWith(withPromise.executable, stackDefaults),
    [...packaged, '--reb-request-stacks', '--reb-request-stacks', '--reb-promise-stacks', '--reb-promise-stacks'],
    withPromise.framework);
  const strictPromise = await launchWith(prePromise.executable, {...stackDefaults, REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED:'0'});
  assert.equal(strictPromise.status, 1, strictPromise.stderr);
  assert.match(strictPromise.stderr, /does not define the requested V8 flag --reb-promise-stacks \(from REB_NATIVE_PROMISE_STACKS=1\)/);
  console.log('PASS packaged request stacks with promise stacks chosen drop promise stacks from a Brave that lacks them; an explicit request stays strict');

  // Request stacks default on, as in the app, when the mask holds Network and
  // Artifact. The default looks for the flag once: a Brave without it starts
  // without stacks, and one with it is then checked like any requested flag.
  // A mask without Network never asks, and an explicit request stays strict.
  const stackDefault = {...switches.packaged, REB_NATIVE_REQUEST_STACKS:''};
  const withoutStacks = await launchWith(preInvocation.executable, stackDefault);
  accepted(withoutStacks, [...packaged, '--reb-request-stacks'], preInvocation.framework);
  const withStacks = await braveApp({framework: [...allNames, 'reb_request_stacks']});
  const stacksOn = await launchWith(withStacks.executable, stackDefault);
  accepted(stacksOn, [...packaged, '--reb-request-stacks', '--reb-request-stacks'], withStacks.framework);
  accepted(await launchWith(preInvocation.executable, {...stackDefault, REB_CAPTURE_CATEGORY_MASK:'3839'}),
    packaged, preInvocation.framework);
  refused(await launchWith(preInvocation.executable, {...switches.packaged, REB_NATIVE_REQUEST_STACKS:'1'}),
    undefinedCause(preInvocation.executable, preInvocation.framework, ['--reb-request-stacks']));
  console.log('PASS request stacks default on where Brave defines them and drop with a launch line where it does not; an explicit request stays strict');

  // Request content capture is a Chromium switch, not a V8 flag. Invalid values
  // and masks without Network and Artifact refuse before any helper starts.
  const content = await braveApp({framework: allNames});
  const misconfigured = (result, cause) => {
    assert.equal(result.status, 2, result.stderr);
    assert.deepEqual(result.stderr.trimEnd().split('\n'), [cause]);
    assert.deepEqual(result.receipts, [], 'A configuration refusal starts no helper and no browser');
  };
  misconfigured(await launchWith(content.executable, {REB_CAPTURE_REQUEST_CONTENT:'yes'}),
    `${prefix}REB_CAPTURE_REQUEST_CONTENT must be 0 or 1.`);
  for (const mask of ['256', '1024', '3839']) {
    misconfigured(await launchWith(content.executable, {REB_CAPTURE_REQUEST_CONTENT:'1', REB_CAPTURE_CATEGORY_MASK:mask}),
      `${prefix}REB_CAPTURE_REQUEST_CONTENT requires Network and Artifact category bits (mask 1280).`);
  }
  const contentAccepted = await launchWith(content.executable, {REB_CAPTURE_REQUEST_CONTENT:'1'});
  accepted(contentAccepted, [], content.framework);
  console.log('PASS request content capture validates its value and categories before any helper or browser');

  // Complete recording is a Chromium switch, which a Brave that does not define
  // it ignores without a word, and one that defines it may still have no
  // recorder. Either would record the lesser session this one claims not to be,
  // so the launcher looks for the recorder's own switch in the browser code and
  // refuses before any helper or browser starts: only a Brave that has it is
  // started with the switch, and a session that did not ask never looks.
  const completeName = 'reb-recorder-socket';
  const completeSwitches = {REB_COMPLETE_RECORDING:'1', REB_NATIVE_QUIET_MODE:'1', REB_NATIVE_WASM_DISPATCH:'',
    REB_NATIVE_WASM_CALL_INDIRECT:'', REB_NATIVE_REQUEST_STACKS:'', REB_CAPTURE_REQUEST_CONTENT:''};
  const completeCause = executable => `${prefix}Brave at ${executable} does not define --${completeName}, so it has no ` +
    'recorder and cannot record completely. A newer Brave Browser Development build is needed: use the one released with this Origin Trace, ' +
    'or rebuild Brave from this checkout. Or start without complete recording (REB_COMPLETE_RECORDING=0). No session was started.';
  const completeLocate = executable => `${prefix}Cannot locate the browser code of Brave at ${executable}, so its ` +
    'support for complete recording cannot be checked, and a session is never started that claims complete recording ' +
    'without it. Set REB_BRAVE_BINARY to <App>.app/Contents/MacOS/<executable> inside a complete Brave build, or start ' +
    'without complete recording (REB_COMPLETE_RECORDING=0).';
  const completeScan = file => `-a -q -F -e ${completeName} ${file}`;
  const completeScans = result => result.allScans.filter(line => line.includes(`-e ${completeName}`));
  // Its V8 flags are the ones it implies: quiet mode and request stacks, the last strict, and no Wasm dispatch
  // sampling, because the stream holds every branch. Then V8's own stream writer, which a Brave without it would leave recording nothing, and the code cache
  // source hash, which every V8 defines and which makes a cache check the text.
  const completeFlags = ['--reb-ignore-debugger-statements', '--reb-recording', '--reb-request-stacks',
    '--code-cache-source-hash-sha256'];
  const completeNames = [...allNames, 'reb_request_stacks', 'reb_recording', 'code_cache_source_hash_sha256'];
  const releaseWith = await braveApp({framework: [...completeNames, completeName]});
  const releaseResult = await launchWith(releaseWith.executable, completeSwitches);
  accepted(releaseResult, completeFlags, releaseWith.framework);
  assert.deepEqual(completeScans(releaseResult), [completeScan(releaseWith.framework)],
    'the name is looked for once, in the framework Brave loads');
  const releaseWithout = await braveApp({framework: completeNames});
  const releaseRefused = await launchWith(releaseWithout.executable, completeSwitches);
  refused(releaseRefused, completeCause(releaseWithout.executable));
  assert.deepEqual([...releaseRefused.scans].sort(), completeFlags.map(flag => scanOf(flag, releaseWithout.framework)).sort(),
    'the V8 flags are checked first and the switch last, each in the one file that holds it');
  // Sampling asked for beside the recording wins, with both probes or the one named.
  for (const [asked, sampled] of [
    [{REB_NATIVE_WASM_EVERY_RECORD:'1'}, ['--reb-wasm-br-table-dispatch', '--reb-wasm-call-indirect-dispatch']],
    [{REB_NATIVE_WASM_DISPATCH:'1'}, ['--reb-wasm-br-table-dispatch']],
  ]) {
    accepted(await launchWith(releaseWith.executable, {...completeSwitches, ...asked}), [...completeFlags, ...sampled],
      releaseWith.framework);
  }
  // A Brave whose V8 does not define the code cache hash flag is refused for it, by name, though it has the recorder and
  // every other flag: a code cache that is accepted for any text of the same length would run a script other than the
  // text its record digests.
  const releaseNoHash = await braveApp({framework: [...completeNames.filter(name => name !== 'code_cache_source_hash_sha256'), completeName]});
  const releaseNoHashResult = await launchWith(releaseNoHash.executable, completeSwitches);
  refused(releaseNoHashResult, undefinedCause(releaseNoHash.executable, releaseNoHash.framework, ['--code-cache-source-hash-sha256']));
  assert.deepEqual([...releaseNoHashResult.scans].sort(), completeFlags.map(flag => scanOf(flag, releaseNoHash.framework)).sort(),
    'every V8 flag is checked, and only the missing one is named');
  // A Brave that only carries the switch to its pages has no recorder yet.
  const switchOnly = await braveApp({framework: [...completeNames, 'reb-complete-recording']});
  refused(await launchWith(switchOnly.executable, completeSwitches), completeCause(switchOnly.executable));
  // A name in a framework Chromium never loads, or only in the V8 library, is not the browser's.
  const decoyBrowser = await braveApp({framework: completeNames, other: [completeName], libv8: [completeName]});
  refused(await launchWith(decoyBrowser.executable, completeSwitches), completeCause(decoyBrowser.executable));
  // A component build keeps the browser code in libchrome_dll.dylib and V8 in libv8.dylib.
  const componentWith = await braveApp({marker: '@rpath/libchrome_dll.dylib', libv8: completeNames, chromeDll: [completeName]});
  const componentResult = await launchWith(componentWith.executable, completeSwitches);
  accepted(componentResult, completeFlags, componentWith.libv8);
  assert.deepEqual(completeScans(componentResult), [completeScan(join(componentWith.output, 'libchrome_dll.dylib'))]);
  const componentWithout = await braveApp({marker: '@rpath/libchrome_dll.dylib', libv8: completeNames, chromeDll: []});
  refused(await launchWith(componentWithout.executable, completeSwitches), completeCause(componentWithout.executable));
  const componentMissing = await braveApp({marker: '@rpath/libchrome_dll.dylib', libv8: [...completeNames, completeName]});
  refused(await launchWith(componentMissing.executable, completeSwitches), completeLocate(componentMissing.executable));
  const unlocatable = await braveApp({frameworks: false});
  // The V8 flags it implies are read first, so an app without its framework is refused for that.
  refused(await launchWith(unlocatable.executable, completeSwitches), locateCause(unlocatable.executable, completeFlags));
  // A session that did not ask for it never looks for the name, and a Brave without it starts as before.
  const askedNot = await launchWith(releaseWithout.executable, switches.packaged);
  assert.deepEqual(completeScans(askedNot), []);
  assert.doesNotMatch(askedNot.stderr, /complete recording/i);

  // A light recording needs the same recorder and a V8 flag of its own. A V8 that knows only the full stream is
  // refused by that flag's name, and the session takes no Wasm samples.
  const lightSwitches = {...completeSwitches, REB_COMPLETE_RECORDING:'0', REB_LIGHT_RECORDING:'1', REB_NATIVE_REQUEST_STACKS:'0'};
  const lightFlags = ['--reb-ignore-debugger-statements', '--reb-recording-inputs', '--code-cache-source-hash-sha256'];
  const lightNames = [...completeNames, 'reb_recording_inputs'];
  settings['--reb-recording-inputs'] = ['REB_LIGHT_RECORDING=1', 'REB_LIGHT_RECORDING=0'];
  settings['--code-cache-source-hash-sha256'] = settings['--reb-recording-inputs'];
  const lightWith = await braveApp({framework: [...lightNames, completeName]});
  const lightResult = await launchWith(lightWith.executable, lightSwitches);
  accepted(lightResult, lightFlags, lightWith.framework);
  assert.deepEqual(completeScans(lightResult), [completeScan(lightWith.framework)]);
  refused(await launchWith(releaseWith.executable, lightSwitches),
    undefinedCause(releaseWith.executable, releaseWith.framework, ['--reb-recording-inputs']));
  const lightNoRecorder = await braveApp({framework: lightNames});
  refused(await launchWith(lightNoRecorder.executable, lightSwitches), completeCause(lightNoRecorder.executable)
    .replace('record completely', 'record its inputs').replace('without complete recording (REB_COMPLETE_RECORDING=0)',
      'without light recording (REB_LIGHT_RECORDING=0)'));
  settings['--code-cache-source-hash-sha256'] = settings['--reb-recording'];
  const noSamples = `${prefix}REB_LIGHT_RECORDING takes no Wasm samples, which would slow the page it is to leave near its own ` +
    'speed: leave the REB_NATIVE_WASM switches unset. A replay of the recording has every step.';
  const lightContent = `${prefix}REB_LIGHT_RECORDING keeps request content, so it cannot start with ` +
    'REB_CAPTURE_REQUEST_CONTENT=0 or a category mask without Network and Artifact (1280).';
  for (const [options, cause] of [
    [{REB_COMPLETE_RECORDING:'1'}, `${prefix}REB_COMPLETE_RECORDING and REB_LIGHT_RECORDING name two different recordings of one session. Set one of them.`],
    [{REB_CAPTURE_REQUEST_CONTENT:'0'}, lightContent],
    [{REB_CAPTURE_CATEGORY_MASK:'512'}, lightContent],
    ...['1280', '1281'].map(mask => [{REB_CAPTURE_CATEGORY_MASK:mask},
      `${prefix}REB_LIGHT_RECORDING records every category, so REB_CAPTURE_CATEGORY_MASK must be 4095 or unset.`]),
    [{REB_NATIVE_WASM_DISPATCH:'1'}, noSamples],
    [{REB_NATIVE_WASM_CALL_INDIRECT:'1'}, noSamples],
    [{REB_LIGHT_RECORDING:'yes'}, `${prefix}REB_LIGHT_RECORDING must be 0 or 1.`],
  ]) {
    misconfigured(await launchWith(lightWith.executable, {...lightSwitches, ...options}), cause);
  }
  // What complete recording implies is on whatever the mask or the inherited switches say, so a
  // setting that would narrow it is refused rather than started as a lesser recording.
  const allowlist = join(dirname(releaseWith.executable), 'module-allowlist');
  await writeFile(allowlist, `${'a'.repeat(64)}\n`);
  const complete = variable => `${prefix}REB_COMPLETE_RECORDING keeps request content and request stacks, ` +
    `so it cannot start with ${variable}=0. Leave it unset.`;
  for (const [options, cause] of [
    [{REB_CAPTURE_REQUEST_CONTENT:'0'}, complete('REB_CAPTURE_REQUEST_CONTENT')],
    [{REB_NATIVE_REQUEST_STACKS:'0'}, complete('REB_NATIVE_REQUEST_STACKS')],
    [{REB_NATIVE_WASM_DISPATCH:'1', REB_NATIVE_WASM_EVERY_RECORD:'0'},
      `${prefix}Wasm samples beside a complete recording keep every record, so it cannot start with REB_NATIVE_WASM_EVERY_RECORD=0. Leave it unset.`],
    [{REB_NATIVE_WASM_FUNCTION_DENY:'4'}, `${prefix}REB_COMPLETE_RECORDING keeps every Wasm record, so it takes no Wasm sample count, function filter or module allowlist.`],
    ...[{REB_NATIVE_WASM_FUNCTION_ALLOW:'4'}, {REB_NATIVE_WASM_MODULE_ALLOWLIST:allowlist}].map(options => [options,
      `${prefix}REB_COMPLETE_RECORDING keeps every Wasm record, so it takes no Wasm sample count, function filter or module allowlist.`]),
    [{REB_CAPTURE_CATEGORY_MASK:'1792'}, `${prefix}REB_COMPLETE_RECORDING records every category, so REB_CAPTURE_CATEGORY_MASK must be 4095 or unset.`],
    [{REB_COMPLETE_RECORDING:'yes'}, `${prefix}REB_COMPLETE_RECORDING must be 0 or 1.`],
  ]) {
    misconfigured(await launchWith(releaseWith.executable, {...completeSwitches, ...options}), cause);
  }
  console.log('PASS complete recording turns on what it implies, refuses what would narrow it, and starts only a Brave that has the recorder');

  // The packaged app now sets REB_CONSOLE_DOCUMENT_START=1 and, in Content
  // mode, REB_CAPTURE_REQUEST_CONTENT=1 by default. Both are Chromium switches,
  // not V8 flags: the preflight never looks for them, so a Brave built before
  // the document-start overlay (the v0.5.0 build, which defines exactly the
  // packaged V8 flags) still starts with them, and only a bad value refuses.
  misconfigured(await launchWith(content.executable, {REB_CONSOLE_DOCUMENT_START:'yes'}),
    `${prefix}REB_CONSOLE_DOCUMENT_START must be 0 or 1.`);
  const beforeDocumentStart = await braveApp({framework: allNames.slice(0, 3)});
  accepted(await launchWith(beforeDocumentStart.executable, {...switches.packaged, REB_CONSOLE_DOCUMENT_START:'1',
    REB_CAPTURE_REQUEST_CONTENT:'1'}), packaged, beforeDocumentStart.framework);
  // The permission reaches Brave only beside a live Console binding, and only
  // when asked for. A launch without a binding passes no Console switch at all.
  const bindingDirectory = await realpath(await mkdtemp(join(tmpdir(), 'reb-console-binding-')));
  const bindingSocket = join(bindingDirectory, 'console.sock');
  const listener = (await import('node:net')).createServer();
  await new Promise(done => listener.listen(bindingSocket, done));
  try {
    await writeFile(join(bindingDirectory, 'token'), 'synthetic');
    const consoleCode = section('if [[ "${native_console_session_id}" =~', '"${brave_binary}" "${brave_arguments[@]}"');
    for (const [binding, permission, expected] of [
      ['7', 1, true], ['7', 0, false], ['', 1, false], ['0', 1, false]]) {
      const result = spawnSync(shell, ['-c', `set -eu; brave_arguments=(); console_document_start=${permission}; native_console_session_id='${binding}'; native_console_socket="$TEST_SOCKET"; native_console_token="$TEST_TOKEN"; ${consoleCode}
printf '%s\\n' "${'${brave_arguments[@]-}'}"`], {env:{...process.env, TEST_SOCKET:bindingSocket, TEST_TOKEN:join(bindingDirectory, 'token')}, encoding:'utf8'});
      assert.equal(result.status, 0, result.stderr);
      const passed = result.stdout.trimEnd().split('\n');
      assert.equal(passed.includes('--reb-native-console-document-start'), expected, `binding ${binding || 'absent'} permission ${permission}`);
      assert.equal(passed.includes('--reb-native-console-live-binding'), /^[1-9]/.test(binding));
    }
  } finally {
    await new Promise(done => listener.close(done));
    await rm(bindingDirectory, {recursive:true, force:true});
  }
  console.log('PASS document-start permission is a Chromium switch outside the V8 preflight, starts a pre-overlay Brave, and reaches Brave only with a live Console binding');

  // One mask grammar with the packaged app: tools/check-live-session-failure.swift
  // runs these vectors through LiveSessionCoordinator.categoryMask. The launcher
  // parses the text itself, never as Bash arithmetic, and passes the broker and
  // Brave the normalized decimal value, the only form they read.
  const injected = at('mask-injection');
  const maskVectors = [['', 4095], ['1', 1], ['1280', 1280], ['4095', 4095], ['0400', 400],
    ['0x500', 1280], ['0X500', 1280], ['0x300', 768], ['0x0fff', 4095], ['0000001280', 1280],
    ['0', null], ['4096', null], ['0x', null], ['0x0', null], ['0x1000', null], ['+1280', null],
    ['-1', null], [' 1280', null], ['1280 ', null], ['1+1', null], ['abc', null], ['1e3', null],
    ['0b11', null], ['12345678901', null], ['0x123456789', null], ['１２', null],
    ['0x１２', null], ['0xａ', null],
    [`a[$(touch ${injected})]`, null]];
  const maskCode = section('# One category mask grammar', '# A default turns on only when the mask holds');
  for (const [value, expected] of maskVectors) {
    const result = spawnSync(shell, ['-c', `set -eu; fail_live_session() { shift; printf '%s' "$*"; exit 2; }
category_mask_setting="\${1:-4095}"; ${maskCode}printf '%s' "\${category_mask}"`, 'mask', value], {encoding:'utf8'});
    if (expected === null) {
      assert.equal(result.status, 2, `${JSON.stringify(value)}: ${result.stdout}`);
      assert.match(result.stdout, /^REB_CAPTURE_CATEGORY_MASK must be a category mask from 1 to 4095/);
    } else {
      assert.equal(result.status, 0, `${JSON.stringify(value)}: ${result.stderr}`);
      assert.equal(result.stdout, String(expected), JSON.stringify(value));
    }
  }
  await assert.rejects(access(injected), {code:'ENOENT'}, 'Mask text is never evaluated');
  const maskCause = `${prefix}REB_CAPTURE_CATEGORY_MASK must be a category mask from 1 to 4095, written as up to 10 decimal digits or 0x and up to 8 hex digits.`;
  for (const mask of ['0x', 'all', '8191']) {
    misconfigured(await launchWith(content.executable, {REB_CAPTURE_CATEGORY_MASK:mask}), maskCause);
  }
  misconfigured(await launchWith(content.executable, {REB_CAPTURE_REQUEST_CONTENT:'1', REB_CAPTURE_CATEGORY_MASK:'0x300'}),
    `${prefix}REB_CAPTURE_REQUEST_CONTENT requires Network and Artifact category bits (mask 1280).`);
  accepted(await launchWith(content.executable, {REB_CAPTURE_REQUEST_CONTENT:'1', REB_CAPTURE_CATEGORY_MASK:'0x500'}), [], content.framework);
  console.log('PASS category masks share the packaged app grammar, refuse other text before any helper, and reach helpers as decimal');

  // A wrapper's own text is not capability evidence. An executable that names
  // no framework, or names a version that is absent, and an app away from its
  // framework or component libraries cannot be checked.
  const wrapper = at('wrapper brave');
  await writeFile(wrapper, `${recorder('brave')}# ${allNames.join(' ')}\n`, {mode:0o755});
  const unnamed = await braveApp({framework: allNames});
  await writeFile(unnamed.executable, recorder('brave'), {mode:0o755});
  const ambiguous = await braveApp({framework: allNames});
  await writeFile(ambiguous.executable, `${await readFile(ambiguous.executable, 'utf8')}` +
    `# ../Frameworks/${appName} Framework.framework/Versions/152.1.96.0/${appName} Framework\n`, {mode:0o755});
  for (const executable of [wrapper, unnamed.executable, ambiguous.executable, (await braveApp({frameworks: false})).executable,
    (await braveApp({framework: allNames, loads: '150.1.94.0'})).executable,
    (await braveApp({marker: '@rpath/libchrome_dll.dylib'})).executable]) {
    const result = await launchWith(executable, switches.packaged);
    refused(result, locateCause(executable, packaged));
    assert.deepEqual(result.scans, []);
  }
  refused(await launchWith(wrapper, switches.every), locateCause(wrapper, every));
  // A read failure is not evidence that a flag is absent.
  const release = await braveApp({framework: allNames});
  await writeFile(mode.fail, '');
  refused(await launchWith(release.executable, switches.packaged), inspectCause(release.executable, release.framework));
  await rm(mode.fail);
  console.log('PASS wrapper and incomplete builds report an unlocatable V8 library; read errors report an uninspectable one');

  accepted(await launchWith(release.executable, switches.every), every, release.framework);
  // Brave refuses a whole capture over a probe file in any other spelling and
  // says nothing, so each session gets checked copies, and a broken file stops
  // the launch with its cause before any helper starts.
  for (const [setting, kind, name] of [
    ['REB_NATIVE_WASM_GUEST_ADAPTER', 'guest-adapter', 'native-wasm-guest-adapter.json'],
    ['REB_NATIVE_JS_DISPATCH_SITES', 'js-dispatch-sites', 'native-js-dispatch-sites.json'],
  ]) {
    const written = at(`written ${kind}.json`);
    await writeFile(written, '{ "version": 1 }\n');
    const launched = await launchWith(release.executable, {...switches.packaged, [setting]:written});
    assert.deepEqual(launched.receipts, ['broker'], launched.stderr);
    const [call, ...rest] = await lines(prepared);
    assert.deepEqual(rest, [], `${setting} alone is prepared`);
    const [, input, output] = call.match(/^--prepare \S+ --input (.+) --output (.+)$/);
    assert.equal(call, `--prepare ${kind} --input ${written} --output ${output}`);
    assert.equal(input, written);
    assert.match(output, new RegExp(`^${at('sessions')}/[0-9]+/${name.replaceAll('.', '\\.')}$`));
    assert.equal(await readFile(output, 'utf8'), '{"version":1}');
    assert.equal(await readFile(written, 'utf8'), '{ "version": 1 }\n', 'The named file is left as written');
    await writeFile(written, '{"broken":1}');
    const refusal = await launchWith(release.executable, {...switches.packaged, [setting]:written});
    assert.equal(refusal.status, 2, refusal.stderr);
    assert.deepEqual(refusal.stderr.trimEnd().split('\n'),
      [`${prefix}${setting} ${written} is not valid at /sites/0: a broken rule`]);
    assert.deepEqual(refusal.receipts, [], 'A refused probe file must start no helper and no browser');
  }
  // A Brave from before the read and if ladder shapes refuses a whole file
  // that names one. Its launch keeps the sites it can observe, says how many it
  // left out, and is refused when none is left; a newer Brave gets them all.
  const shapeNames = 'switch, indexed-call, indexed-read, compare-chain';
  const readFixture = await braveApp({framework: [...allNames, shapeNames]});
  const shaped = at('shaped.json');
  const copy = async () => readFile((await lines(prepared))[0].match(/--output (.+)$/)[1], 'utf8');
  const mixedSites = '{"sites":[{"shape":"switch"},{"shape":"indexed-read"},{"shape":"compare-chain"}],"version":1}';
  await writeFile(shaped, mixedSites);
  const shapedSwitches = {...switches.packaged, REB_NATIVE_JS_DISPATCH_SITES:shaped};
  const keptAll = await launchWith(readFixture.executable, shapedSwitches);
  assert.deepEqual(keptAll.receipts, ['broker'], keptAll.stderr);
  assert.equal(await copy(), mixedSites);
  assert.doesNotMatch(keptAll.stdout, /left out/);
  // The number the start answer carries, said for every session.
  const counted = count => new RegExp(`^REB_LIVE_SESSION_JS_DISPATCH_LEFT_OUT: ${count}$`, 'm');
  assert.match(keptAll.stdout, counted(0));
  const olderBrave = await launchWith(release.executable, shapedSwitches);
  assert.deepEqual(olderBrave.receipts, ['broker'], olderBrave.stderr);
  assert.match(olderBrave.stdout, /This Brave cannot observe handler reads or if ladders, so 2 of the JavaScript dispatch sites are left out\./);
  assert.match(olderBrave.stdout, counted(2));
  assert.equal(await copy(), '{"calls only":1}');
  await writeFile(shaped, '{"sites":[{"shape":"switch"}],"version":1}');
  const onlyOlder = await launchWith(release.executable, shapedSwitches);
  assert.deepEqual(onlyOlder.receipts, ['broker'], onlyOlder.stderr);
  assert.doesNotMatch(onlyOlder.stdout, /left out/, 'nothing is left out of a file with only the older shapes');
  await writeFile(shaped, '{"sites":[{"shape":"indexed-read"}],"version":1}');
  const nothingLeft = await launchWith(release.executable, shapedSwitches);
  assert.equal(nothingLeft.status, 1, nothingLeft.stderr);
  assert.match(nothingLeft.stderr, /cannot observe any site in REB_NATIVE_JS_DISPATCH_SITES: .*names no switch or indexed-call site/);
  assert.deepEqual(nothingLeft.receipts, []);
  // A Brave that arms documents only says so whatever the shapes, and one that
  // names the worker realms says nothing.
  const realmNames = 'document, dedicated-worker, shared-worker, service-worker, worklet, audio-worklet';
  const workerFixture = await braveApp({framework: [...allNames, `${shapeNames}. Known realms: ${realmNames}`]});
  const workersSaid = /records JavaScript dispatch in documents only/;
  await writeFile(shaped, '{"sites":[{"shape":"switch"}],"version":1}');
  const withWorkers = await launchWith(workerFixture.executable, shapedSwitches);
  assert.deepEqual(withWorkers.receipts, ['broker'], withWorkers.stderr);
  assert.doesNotMatch(withWorkers.stdout, workersSaid);
  assert.doesNotMatch(withWorkers.stdout, /left out/, 'the longer message still names the shapes');
  for (const older of [release, readFixture]) {
    const documentsOnly = await launchWith(older.executable, shapedSwitches);
    assert.deepEqual(documentsOnly.receipts, ['broker'], documentsOnly.stderr);
    assert.match(documentsOnly.stdout, workersSaid);
  }
  const noSites = await launchWith(release.executable, switches.packaged);
  assert.doesNotMatch(noSites.stdout, workersSaid, 'nothing is said without dispatch sites');
  assert.match(noSites.stdout, counted(0));
  assert((await readFile(join(root, 'scripts/live-session/preflight.sh'), 'utf8')).includes(`'${realmNames}'`));
  // The text the launcher looks for is the one the browser code holds. Two
  // adjacent literals there become one string.
  const sessionSource = (await readFile(join(root, 'browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_probe_session.cc'), 'utf8')).replaceAll(/"\s+"/g, '');
  assert(sessionSource.includes(`Known shapes: ${shapeNames}. Known realms: ${realmNames}"`));
  assert((await readFile(join(root, 'scripts/live-session/preflight.sh'), 'utf8')).includes(`'${shapeNames}'`));
  console.log('PASS a Brave without the read and if ladder shapes is launched with the sites it knows and says how many were left out');
  console.log('PASS native probe files reach Brave as checked copies in the session folder; a broken one stops the launch with its cause before any helper');
  accepted(await launchWith(release.executable, switches.packaged), packaged, release.framework);
  const componentDll = await braveApp({marker: '@rpath/libchrome_dll.dylib', libv8: allNames});
  accepted(await launchWith(componentDll.executable, switches.every), every, componentDll.libv8);
  const componentV8 = await braveApp({marker: '@rpath/libv8.dylib', libv8: allNames});
  accepted(await launchWith(componentV8.executable, switches.packaged), packaged, componentV8.libv8);
  // Symlinks resolve before anything is derived: a two-hop executable link with
  // a relative hop, and a linked app whose directory holds a decoy libv8.dylib.
  await symlink(release.executable, at('brave link'));
  await symlink('brave link', at('brave relative link'));
  accepted(await launchWith(at('brave relative link'), switches.packaged), packaged, release.framework);
  await mkdir(at('links'));
  await symlink(componentDll.bundle, join(at('links'), `${appName}.app`));
  await writeFile(join(at('links'), 'libv8.dylib'), image());
  accepted(await launchWith(join(at('links'), `${appName}.app/Contents/MacOS`, appName), switches.packaged),
    packaged, componentDll.libv8);
  // A relative path still resolves when an exported CDPATH makes cd print.
  accepted(await launchWith(`${appName}.app/Contents/MacOS/${appName}`, {...switches.packaged, CDPATH:'.'},
    release.output), packaged, release.framework);
  // A universal executable repeats the same literal once per architecture.
  const universal = await braveApp({framework: allNames});
  await writeFile(universal.executable, `${await readFile(universal.executable, 'utf8')}` +
    `# ../Frameworks/${appName} Framework.framework/Versions/${version}/${appName} Framework\n`, {mode:0o755});
  accepted(await launchWith(universal.executable, switches.packaged), packaged, universal.framework);
  console.log('PASS release, component, universal, relative and symlinked builds that define every flag pass the preflight');

  for (const fixture of [stale, none]) {
    const result = await launchWith(fixture.executable, switches.none);
    assert.equal(result.status, 1, result.stderr);
    assert.deepEqual(result.receipts, ['broker']);
    // No V8 flag is looked for. The browser's own switch names for request bodies and canvas
    // images are (both are on by default), because Chromium ignores a switch it does not define.
    assert.deepEqual(result.scans, []);
    const switchNames = result.allScans.filter(line => line.includes(' -e reb-capture-')).map(line => line.split(' ')[4]);
    assert(switchNames.every(name => ['reb-capture-request-content', 'reb-capture-canvas-images'].includes(name)),
      result.allScans.join('\n'));
  }
  console.log('PASS no V8 flag preflight runs when no native V8 flag is requested');

  // The capture configuration records what the browser's own code says about the captures that
  // need its support, so the completeness verdict names a browser that lacks one instead of
  // reading the capture as recorded (Chromium ignores a switch it does not define).
  const configurationOf = async () => {
    // A session folder is named for its process, so the newest configuration is the last launch's.
    let newest = null;
    for (const name of (await readdir(at('sessions'))).filter(name => /^[0-9]+$/.test(name))) {
      const file = join(at('sessions'), name, 'capture-configuration-v1.json');
      const written = await stat(file).then(info => info.mtimeMs, () => null);
      if (written !== null && (!newest || written >= newest.written)) newest = {file, written};
    }
    return JSON.parse(await readFile(newest.file, 'utf8'));
  };
  const supportOf = async () => (await configurationOf()).support;
  const bothSwitches = ['reb-capture-request-content', 'reb-capture-canvas-images'];
  const supported = await braveApp({framework: [...bothSwitches, ...allNames]});
  await launchWith(supported.executable, switches.packaged);
  const {support: onEverywhere, browser_version: browserVersion} = await configurationOf();
  // The version of the framework the executable names, not of the newest one beside it.
  assert.equal(browserVersion, version);
  assert.deepEqual([onEverywhere.request_content, onEverywhere.canvas_images, onEverywhere.wasm_dispatch,
    onEverywhere.wasm_call_indirect], ['on', 'on', 'on', 'on'], JSON.stringify(onEverywhere));
  await launchWith(none.executable, switches.none);
  const lacking = await supportOf();
  assert.deepEqual([lacking.request_content, lacking.canvas_images, lacking.wasm_dispatch, lacking.wasm_call_indirect],
    ['browser_unsupported', 'browser_unsupported', 'off', 'off'], JSON.stringify(lacking));
  const onlyContent = await braveApp({framework: [bothSwitches[0]]});
  await launchWith(onlyContent.executable, switches.none);
  const half = await supportOf();
  assert.deepEqual([half.request_content, half.canvas_images], ['on', 'browser_unsupported'], JSON.stringify(half));
  // A browser that cannot be inspected is not read as one that has the switch.
  const uninspectable = await braveApp({frameworks: false});
  await launchWith(uninspectable.executable, switches.none);
  const {support: unknown, browser_version: unknownVersion} = await configurationOf();
  assert.equal(unknownVersion, null, 'a version that cannot be read is not guessed');
  assert.deepEqual([unknown.request_content, unknown.canvas_images], ['unknown', 'unknown'], JSON.stringify(unknown));
  // A capture that was not asked for is not looked for.
  await launchWith(none.executable, {REB_CAPTURE_REQUEST_CONTENT:'0', REB_CAPTURE_CANVAS_IMAGES:'0'});
  const notAsked = await supportOf();
  assert.deepEqual([notAsked.request_content, notAsked.canvas_images], ['off', 'off'], JSON.stringify(notAsked));
  console.log('PASS the capture configuration records the browser\'s version, and whether the browser has the switches request bodies and canvas images need: on, browser_unsupported, unknown, or off when not asked');

  // A refusal decided by the first scan still waits for every other reader.
  await writeFile(mode.slow, '');
  const slow = await launchWith(none.executable, switches.packaged);
  refused(slow, undefinedCause(none.executable, none.framework, packaged));
  assert.deepEqual([...slow.finished].sort(), packaged.map(flag => scanOf(flag, none.framework)).sort());
  await rm(mode.slow);
  // Stopping the launcher mid-scan stops and reaps every reader.
  await writeFile(mode.hold, '');
  const alive = pid => {
    try { process.kill(pid, 0); return true; }
    catch (error) { if (error.code === 'ESRCH') return false; throw error; }
  };
  const stopMidScan = async (script, signal, code, readerCount,
    {executable = release.executable, requested = switches.packaged} = {}) => {
    await clearReceipts();
    const child = spawn(shell, [script], {env:launchEnvironment(executable, requested)});
    let output = '';
    for (const pipe of [child.stdout, child.stderr]) pipe.on('data', chunk => { output += chunk; });
    const exited = new Promise(resolveExit => child.once('exit', (exitCode, exitSignal) => resolveExit({exitCode, exitSignal})));
    let readers = [];
    let timer;
    try {
      for (const deadline = Date.now() + 10000; readers.length < readerCount;) {
        assert(Date.now() < deadline && child.exitCode === null, `Readers did not start: ${output}`);
        await new Promise(resolvePause => setTimeout(resolvePause, 20));
        readers = (await lines(started)).map(Number);
      }
      child.kill(signal);
      const result = await Promise.race([exited, new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`Launcher survived ${signal}: ${output}`)), 8000);
      })]);
      assert.deepEqual(result, {exitCode: code, exitSignal: null}, output);
      for (const pid of readers) assert.equal(alive(pid), false, `${signal} left reader ${pid} running`);
      assert.deepEqual(await lines(receipts), []);
    } finally {
      clearTimeout(timer);
      for (const pid of readers) if (alive(pid)) process.kill(pid, 'SIGKILL');
      if (child.exitCode === null) child.kill('SIGKILL');
    }
  };
  const launcherPath = join(root, 'scripts/run-live-session.sh');
  for (const [signal, code] of [['SIGTERM', 143], ['SIGINT', 130]]) {
    await stopMidScan(launcherPath, signal, code, packaged.length);
  }
  // The app's request and promise stack scans run one at a time before the
  // flag scans, the promise scan only after the request scan finds its flag.
  // Each stops the same way: a foreground reader would leave Bash dead of
  // SIGTERM with the reader still running, and would hold SIGINT until it
  // finished and then carry on into the helpers.
  const stackScans = await braveApp({framework: [...allNames, 'reb_request_stacks', 'reb_promise_stacks']});
  const stackScan = {executable: stackScans.executable, requested: stackDefaults};
  for (const held of ['reb_request_stacks', 'reb_promise_stacks']) {
    await writeFile(mode.hold, held);
    for (const [signal, code] of [['SIGTERM', 143], ['SIGINT', 130]]) {
      await stopMidScan(launcherPath, signal, code, 1, stackScan);
    }
  }
  await writeFile(mode.hold, '');
  // Waiting for a closing Brave to release the profile stops the same way, the
  // parked sleep standing for the reader. A stand-in holds the profile for the
  // whole case, so a launcher that drops the signal stays in the wait.
  const heldProfile = at('held-profile');
  await mkdir(heldProfile);
  holder = spawn('perl', ['-e', 'sleep shift', '60', `--user-data-dir=${heldProfile}`], {stdio:'ignore'});
  await symlink(`test-host-${holder.pid}`, join(heldProfile, 'SingletonLock'));
  const heldWait = {requested: {...switches.packaged, REB_BRAVE_PROFILE: heldProfile}};
  await writeFile(mode.holdWait, '');
  for (const [signal, code] of [['SIGTERM', 143], ['SIGINT', 130]]) {
    await stopMidScan(launcherPath, signal, code, 1, heldWait);
  }
  // A signal can arrive after a reader is forked but before its PID is saved.
  // A copy of the launcher pauses at exactly that point; a foreground command
  // defers the trap until it ends, so the trap runs inside that window.
  const forkLine = '    LC_ALL=C grep -a -q -F -e "${flag//-/_}" "${image}" &\n';
  assert(launch.includes(forkLine), 'Missing live launcher boundary: V8 flag scan fork');
  const stackForkLine = '  LC_ALL=C grep -a -q -F -e "${name}" "${image}" &\n';
  assert(launch.includes(stackForkLine), 'Missing live launcher boundary: stack scan fork');
  const waitForkLine = '    sleep 0.2 &\n';
  assert(launch.includes(waitForkLine), 'Missing live launcher boundary: profile release wait fork');
  // The copy keeps the launcher's layout, its parts beside it, and pauses in
  // the part that forks the readers.
  const windowed = at('window/run-live-session-window.sh');
  await cp(join(root, 'scripts/live-session'), at('window/live-session'), {recursive:true});
  await writeFile(windowed, await read('scripts/run-live-session.sh'), {mode:0o755});
  const forking = [];
  for (const part of await liveSessionLauncherParts()) {
    const text = await read(`scripts/live-session/${part}`);
    if (![forkLine, stackForkLine, waitForkLine].some(line => text.includes(line))) continue;
    forking.push(part);
    await writeFile(at(`window/live-session/${part}`), text.replace(forkLine, `${forkLine}    sleep 2\n`)
      .replace(stackForkLine, `${stackForkLine}  sleep 2\n`)
      .replace(waitForkLine, `${waitForkLine}    sleep 2\n`));
  }
  assert.equal(forking.length, 1, 'One launcher part forks the V8 flag and stack scans and the release wait');
  await stopMidScan(windowed, 'SIGTERM', 143, 1);
  await writeFile(mode.hold, 'reb_request_stacks');
  await stopMidScan(windowed, 'SIGTERM', 143, 1, stackScan);
  await rm(mode.hold);
  console.log('PASS refusal waits for every scan, and SIGTERM or SIGINT mid-scan, in the flag scans or the request and promise stack scans, and SIGTERM even before a reader PID is saved, stops and reaps every reader');
  await stopMidScan(windowed, 'SIGTERM', 143, 1, heldWait);
  console.log('PASS SIGTERM or SIGINT while a held profile is waited out, and SIGTERM even before the sleep PID is saved, exits 143 or 130, reaps the sleep and starts no helper');
} finally {holder?.kill('SIGKILL'); await rm(preflight,{recursive:true,force:true});}
