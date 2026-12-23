// The filter lists of Shields as the live launcher handles them
// (scripts/live-session/shields-lists.sh): the real launcher on synthetic lists
// and profiles, stopped by its first helper, so no browser starts.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {access, chmod, mkdir, mkdtemp, readFile, readdir, readlink, realpath, rm, stat, symlink, writeFile} from 'node:fs/promises';
import {spawn, spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {readLiveSessionLauncher} from './live-session-launcher.mjs';

const root = fileURLToPath(new URL('..', import.meta.url));
const shell = process.platform === 'darwin' ? '/bin/bash' : 'bash';
const launcher = await readLiveSessionLauncher();
const section = (from, to) => {
  const start = launcher.indexOf(from), end = launcher.indexOf(to, start);
  assert(start >= 0 && end > start, `${from} to ${to}`);
  return launcher.slice(start, end);
};
const defaultList = 'iodkpdagapdfkphljnddpjlldadblomo';
const catalog = 'gkboaolpopklhgplhaaiboijnklogmbc';
const otherList = 'mfddibmblmbccpadfndgakiopmmhebop';
// The key Brave's public catalog has for its default list. Brave derives the list's folder from it.
const defaultKey = 'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAsD/B/MGdz0gh7WkcFARnZTBX9KAw2fuGeogijoI+fET38IK0L+P/trCT2NshqhRNmrDpLzV2+Dmes6PvkA+OdQkUV6VbChJG+baTfr3Oo5PdE0WxmP9Xh8XD7p85DQrk0jJilKuElxpK7Yq0JhcTSc3XNHeTwBVqCnHwWZZ+XysYQfjuDQ0MgQpS/s7U04OZ63NIPe/iCQm32stvS/pEya7KdBZXgRBQ59U6M1n1Ikkp3vfECShbBld6VrrmNrl59yKWlEPepJ9oqUc2Wf2Mq+SDNXROG554RnU4BnDJaNETTkDTZ0Pn+rmLmp1qY5Si0yGsfHkrv3FS3vdxVozOPQIDAQAB';
const analyzer = join(root, 'apps/origin-trace-backend/target/debug/origin-trace-vm');
const folder = await realpath(await mkdtemp(join(tmpdir(), 'reb-shields-lists-')));
const at = (...names) => join(folder, ...names);
const put = async (path, text) => { await mkdir(dirname(path), {recursive:true}); await writeFile(path, text); };
const exists = path => access(path).then(() => true, () => false);

try {
  await mkdir(at('bin'));
  for (const name of ['brave', 'helper']) {
    await writeFile(at('bin', name), '#!/bin/sh\nexit 3\n');
    await chmod(at('bin', name), 0o755);
  }
  // The launcher's first child says whether the setting is in what it was given.
  await writeFile(at('bin/broker'), `#!/bin/sh\nprintf '%s' "\${REB_BRAVE_COMPONENTS-unset}" > '${at('handed on')}'\nexit 3\n`);
  await chmod(at('bin/broker'), 0o755);
  const helper = at('bin/helper');
  const environment = {...Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('REB_'))),
    REB_BRAVE_BINARY:at('bin/brave'), REB_LIVE_SESSION_ROOT:at('sessions'), REB_OPEN_COMMAND:'/usr/bin/true',
    REB_ACTIVE_ENDPOINT_FILE:at('endpoint'), REB_ORIGIN_TRACE_APP:folder, REB_CAPTURE_REQUEST_CONTENT:'0',
    REB_CAPTURE_CANVAS_IMAGES:'0', REB_NATIVE_REQUEST_STACKS:'0', REB_NATIVE_QUIET_MODE:'0',
    REB_NATIVE_WASM_DISPATCH:'0', REB_NATIVE_WASM_CALL_INDIRECT:'0', REB_BROKER_BINARY:at('bin/broker')};
  for (const name of launcher.matchAll(/\$\{(REB_[A-Z_]+_BINARY):-/g)) {
    // Naming the removed transport is itself refused.
    if (name[1] !== 'REB_DEBUGGER_TRANSPORT_BINARY') environment[name[1]] ??= helper;
  }
  const options = settings => [[join(root, 'scripts/run-live-session.sh')], {env:{...environment, ...settings}}];
  const launch = settings => {
    const [argv, spawning] = options(settings);
    return spawnSync(shell, argv, {...spawning, encoding:'utf8'});
  };
  // It reached the first helper, which is after the profile and the record are ready.
  const started = result => {
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, /REB_LIVE_SESSION_FAILURE: Event broker /);
  };
  const recorded = async () => {
    const files = [];
    for (const name of await readdir(at('sessions'))) {
      const file = at('sessions', name, 'capture-configuration-v1.json');
      if (await exists(file)) files.push({file, written:(await stat(file)).mtimeMs});
    }
    files.sort((a, b) => a.written - b.written);
    return JSON.parse(await readFile(files.at(-1).file, 'utf8')).shields_lists;
  };
  const off = {state:'off', default_list_version:null, default_list_sha256:null, components:0, custom_filters:0, subscribed_lists:0};
  const defaultEntry = {uuid:'default', title:'Default Filters', hidden:true, default_enabled:true,
    list_text_component:{component_id:defaultList, base64_public_key:defaultKey}};
  const catalogText = (entry, ...others) => JSON.stringify([{...defaultEntry, ...entry}, ...others]);
  const prepare = async (path, version, text) => {
    await put(join(path, defaultList, version, 'manifest.json'), '{}');
    await put(join(path, defaultList, version, 'list.txt'), text);
    await put(join(path, catalog, '1.0.3', 'manifest.json'), '{}');
    await put(join(path, catalog, '1.0.3', 'list_catalog.json'), catalogText());
    await put(join(path, otherList, '1.0.7', 'manifest.json'), '{}');
  };
  const lists = at('prepared lists');
  await prepare(lists, '1.0.10', '||synthetic.test^\n');
  const profile = at('profile');
  const [compiled, compiledOthers] = [0, 1].map(engine => join(profile, `Default/adblock_cache/engine${engine}.dat`));
  const withLists = {REB_BRAVE_PROFILE:profile, REB_BRAVE_COMPONENTS:lists};
  const loading = {state:'loading', default_list_version:'1.0.10', components:3, custom_filters:0, subscribed_lists:0,
    default_list_sha256:createHash('sha256').update('||synthetic.test^\n').digest('hex')};

  // The profile gets exactly the prepared version, whatever it held: a newer one, which Brave would read
  // instead, a damaged copy of the same one, and compiled lists.
  await put(join(profile, defaultList, '1.0.99', 'manifest.json'), '{}');
  await put(join(profile, defaultList, '1.0.10', 'manifest.json'), '{}');
  await put(compiled, 'compiled by an earlier session');
  started(launch(withLists));
  assert.deepEqual(await readdir(join(profile, defaultList)), ['1.0.10']);
  assert.equal(await readFile(join(profile, defaultList, '1.0.10/list.txt'), 'utf8'), '||synthetic.test^\n');
  assert.equal(await exists(compiled), false);
  assert.deepEqual(await recorded(), loading);

  // It ends with this session: Origin Trace is opened with the launcher's environment, and starts sessions with its own.
  assert.equal(await readFile(at('handed on'), 'utf8'), 'unset');

  // Then a session without lists on the same profile: nothing is left for Brave to load, and it says off.
  for (const settings of [{}, {REB_BRAVE_COMPONENTS:''}, {REB_LOCALHOST_ONLY:'1'}]) {
    started(launch(withLists));
    await put(compiled, 'compiled with the lists');
    started(launch({REB_BRAVE_PROFILE:profile, ...settings}));
    assert.equal(await exists(compiled), false, JSON.stringify(settings));
    assert.equal(await exists(join(profile, defaultList)), false);
    assert.equal(await exists(join(profile, otherList)), false);
    assert.deepEqual(await recorded(), off);
  }
  assert.deepEqual((await readdir(profile)).filter(name => name.includes('origin-trace')), ['.origin-trace-launch.lock'], 'nothing of a launch stays behind but the file it locked');
  console.log('PASS filter lists: the profile holds exactly the prepared version, and a session without lists, localhost-only too, finds none on a used profile');

  // A read-only prepared folder does not make the profile read-only, and a read-only tree an older start left is removed.
  const run = (...command) => assert.equal(spawnSync(command[0], command.slice(1)).status, 0, command.join(' '));
  const readOnly = at('read-only lists');
  await prepare(readOnly, '1.0.10', '||synthetic.test^\n');
  run('chmod', '-R', 'a-w', readOnly);
  try {
    started(launch({...withLists, REB_BRAVE_COMPONENTS:readOnly}));
    assert((await stat(join(profile, defaultList, '1.0.10'))).mode & 0o200, 'the copy is writable');
    started(launch({REB_BRAVE_PROFILE:profile}));
    started(launch(withLists));
    await put(join(profile, '.origin-trace-lists.1', defaultList, 'list.txt'), 'half a copy');
    await put(compiled, 'compiled');
    run('chmod', '-R', 'a-w', join(profile, defaultList), join(profile, '.origin-trace-lists.1'), dirname(compiled));
    started(launch({REB_BRAVE_PROFILE:profile}));
    for (const path of [join(profile, defaultList), join(profile, '.origin-trace-lists.1'), compiled]) {
      assert.equal(await exists(path), false, path);
    }
  } finally {
    run('chmod', '-R', 'u+w', readOnly, profile);
  }
  console.log('PASS filter lists: a read-only folder and what an older start copied from one leave the profile usable');

  // Nothing outside the profile is removed or written, and what a launch cannot vouch for is refused by name.
  const stops = (settings, cause) => {
    const result = launch(settings);
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, cause);
    assert.doesNotMatch(result.stderr, /Event broker/);
  };
  const linked = at('linked');
  const plain = {REB_BRAVE_PROFILE:linked};
  await put(at('elsewhere/adblock_cache/engine0.dat'), 'outside');
  await mkdir(linked);
  await symlink(at('elsewhere'), join(linked, 'Default'));
  stops(plain, /linked\/Default is a link/);
  assert.equal(await readFile(at('elsewhere/adblock_cache/engine0.dat'), 'utf8'), 'outside');
  await rm(at('elsewhere/adblock_cache'), {recursive:true});
  started(launch(plain));
  stops({...plain, REB_BRAVE_COMPONENTS:lists}, /its Default folder is not a link/);
  await rm(join(linked, 'Default'));
  const names = join(linked, 'origin-trace-shields-lists');
  await symlink(at('written outside'), names);
  for (const settings of [plain, {...plain, REB_BRAVE_COMPONENTS:lists}]) stops(settings, /origin-trace-shields-lists is not the file a live session wrote/);
  assert.equal(await exists(at('written outside')), false);
  await rm(names);
  // A names file without its last newline still names its last list.
  await put(join(linked, otherList, '1.0.7/manifest.json'), '{}');
  await writeFile(names, `${defaultList}\n${otherList}`);
  started(launch(plain));
  assert.equal(await exists(join(linked, otherList)), false);
  // Neither the claim nor its lock may be anything a launch did not make: a link would name a file elsewhere.
  const claim = join(linked, '.origin-trace-launch');
  const lock = `${claim}.lock`;
  await rm(lock);
  for (const [path, make] of [[claim, () => mkdir(claim)], [claim, () => writeFile(claim, 'mine')], [lock, () => mkdir(lock)],
    [lock, () => symlink(at('locked outside'), lock)]]) {
    await make();
    stops(plain, new RegExp(`${path.split('/').at(-1).replaceAll('.', '\\.')} was not made by a live session`));
    assert.equal(await exists(at('locked outside')), false);
    await rm(path, {recursive:true});
  }
  started(launch(plain));
  console.log('PASS filter lists: links and stray entries in the profile are refused or repaired, and nothing outside it is touched');

  const claims = async directory => (await readdir(directory)).filter(name => name.startsWith('.origin-trace-launch')).sort();
  // A folder that would block nothing is refused before anything starts, and names what it lacks.
  const refused = (settings, cause) => {
    const result = launch({REB_BRAVE_PROFILE:profile, ...settings});
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, cause);
    assert.doesNotMatch(result.stderr, /Event broker/);
  };
  await mkdir(at('empty'));
  const damaged = at('damaged');
  await prepare(damaged, '1.0.10', '');
  const two = at('two');
  await prepare(two, '1.0.10', 'a');
  await prepare(two, '1.0.11', 'b');
  refused({REB_BRAVE_COMPONENTS:at('empty')}, /does not hold Brave's catalog of filter lists/);
  for (const name of ['damaged', 'two']) refused({REB_BRAVE_COMPONENTS:at(name)}, /does not hold Brave's default filter list/);
  await rm(join(damaged, defaultList, '1.0.10/list.txt'));
  refused({REB_BRAVE_COMPONENTS:damaged}, /does not hold Brave's default filter list/);
  const uncataloged = at('uncataloged');
  await prepare(uncataloged, '1.0.10', 'a');
  await rm(join(uncataloged, catalog), {recursive:true});
  refused({REB_BRAVE_COMPONENTS:uncataloged}, /does not hold Brave's catalog of filter lists/);
  await mkdir(join(uncataloged, catalog, '1.0.3'), {recursive:true});
  await writeFile(join(uncataloged, catalog, '1.0.3/manifest.json'), '{}');
  refused({REB_BRAVE_COMPONENTS:uncataloged}, /does not hold Brave's catalog of filter lists/);
  // Brave compiles the other lists and reports them, so a session that would block nothing by the default
  // one would read as loaded. Every cause ends the start before the profile is touched.
  const doubtful = at('doubtful');
  await prepare(doubtful, '1.0.10', 'a');
  const chosen = at('chosen');
  const uses = {REB_BRAVE_COMPONENTS:doubtful, REB_BRAVE_PROFILE:chosen};
  const kept = join(chosen, 'Default/adblock_cache/engine0.dat');
  await put(kept, 'compiled by an earlier session');
  const turnedOff = {brave:{ad_block:{regional_filters:{default:{enabled:false}}}}};
  const allowedEverywhere = {profile:{content_settings:{exceptions:{shieldsAds:{'*,*':{setting:1}}}}}};
  const region = {uuid:'REGION', title:'A Region', list_text_component:{base64_public_key:Buffer.from('a region').toString('base64')}};
  for (const [text, state, preferences, cause] of [
    ['not a catalog', {}, {}, /a catalog of filter lists that is not JSON/],
    ['[]', {}, {}, /does not name Brave's default list/],
    [catalogText({default_enabled:false}), {}, {}, /names Brave's default list and does not enable it/],
    [catalogText({platforms:['IOS']}), {}, {}, /has Brave's default list for IOS only/],
    [catalogText({hidden:false}), turnedOff, {}, /The browser profile turned Brave's default filter list off/],
    [catalogText(), {}, allowedEverywhere, /has Shields' blocking of trackers and ads disabled for every site/],
    [catalogText({}, {...region, default_enabled:true}), {}, {}, /lacks 1 of the filter lists .* Missing: A Region \([a-p]{32}\)\./],
    [catalogText({}, region), {brave:{ad_block:{regional_filters:{REGION:{enabled:true}}}}}, {}, /Missing: A Region/],
  ]) {
    await writeFile(join(doubtful, catalog, '1.0.3/list_catalog.json'), text);
    await put(join(chosen, 'Local State'), JSON.stringify(state));
    await put(join(chosen, 'Default/Preferences'), JSON.stringify(preferences));
    refused(uses, cause);
    assert(await exists(kept), 'a refused start changes nothing in the profile');
    assert.deepEqual(await claims(chosen), ['.origin-trace-launch.lock'], 'and gives it up');
    // The same profile without lists is not refused.
    started(launch({REB_BRAVE_PROFILE:chosen}));
    await put(kept, 'compiled by an earlier session');
  }
  // Settings with which Shields does block: Brave ignores a choice against its hidden default list.
  await writeFile(join(doubtful, catalog, '1.0.3/list_catalog.json'), catalogText({}, region));
  await writeFile(join(chosen, 'Local State'), JSON.stringify(turnedOff));
  await writeFile(join(chosen, 'Default/Preferences'), '{}');
  started(launch(uses));
  console.log('PASS filter lists: a catalog, a profile or a folder with which Shields would not block by the default list is refused with its cause');

  // The filters of the profile's own apply beside the lists. The record says how many, and nothing has their text.
  await writeFile(join(chosen, 'Local State'), JSON.stringify({brave:{ad_block:{
    custom_filters:'! mine\n||private-custom.test^\nprivate-custom.test##.ad\n\n',
    list_subscriptions:{'https://private-list.test/a':{enabled:true}, 'https://private-list.test/b':{enabled:false}}}}}));
  const downloaded = createHash('sha256').update('https://private-list.test/a').digest('base64').replaceAll('+', '-').replaceAll('/', '_');
  await put(join(chosen, 'Default/FilterListSubscriptionCache', downloaded, 'list_text.txt'), '||private-subscribed.test^\n');
  const counted = launch(uses);
  started(counted);
  const record = await recorded();
  assert.deepEqual([record.custom_filters, record.subscribed_lists], [2, 1]);
  started(launch({REB_BRAVE_PROFILE:chosen}));
  assert.deepEqual(await recorded(), off, 'without lists Brave applies none of them');
  assert.doesNotMatch(counted.stdout + counted.stderr, /private-/);
  for (const name of await readdir(at('sessions'))) {
    const file = at('sessions', name, 'capture-configuration-v1.json');
    if (await exists(file)) assert.doesNotMatch(await readFile(file, 'utf8'), /private-/);
  }
  console.log('PASS filter lists: the custom filters and subscribed lists of a profile are counted in the record, never written');

  refused({REB_BRAVE_COMPONENTS:'relative'}, /must name an absolute folder/);
  refused({REB_BRAVE_COMPONENTS:at('missing')}, /must name an absolute folder/);
  refused({...withLists, REB_LOCALHOST_ONLY:'1'}, /takes no filter lists/);
  console.log('PASS filter lists: an empty, damaged, ambiguous or missing folder is refused before any helper');

  // Two first starts on one profile at one moment: the second waits for the first, and neither fails over its files.
  const start = settings => new Promise(resolve => {
    const [argv, spawning] = options(settings);
    const child = spawn(shell, argv, spawning);
    let stderr = '';
    child.stderr.on('data', chunk => { stderr += chunk; });
    child.stdout.resume();
    child.on('close', status => resolve({status, stderr}));
  });
  for (let round = 0; round < 10; round += 1) {
    const fresh = {...withLists, REB_BRAVE_PROFILE:at(`shared-${round}`)};
    for (const result of await Promise.all([start(fresh), start(fresh)])) started(result);
    assert.deepEqual(await readdir(join(fresh.REB_BRAVE_PROFILE, defaultList)), ['1.0.10']);
    for (const left of (await claims(fresh.REB_BRAVE_PROFILE)).filter(name => !name.endsWith('.lock'))) {
      assert.notEqual(await readlink(join(fresh.REB_BRAVE_PROFILE, left)), identity(process.pid));
    }
  }
  // A claim is its launcher's PID and start time. One whose launcher is gone does not hold the profile,
  // whatever now runs under its PID, and a live one is named.
  const identity = pid => `${pid}@${spawnSync('/bin/ps', ['-o', 'lstart=', '-p', String(pid)],
    {encoding:'utf8', env:{LC_ALL:'C', TZ:'UTC0'}}).stdout.replace(/\n+$/, '')}`;
  const claimAs = async (directory, holder) => {
    await rm(join(directory, '.origin-trace-launch'), {force:true});
    await symlink(holder, join(directory, '.origin-trace-launch'));
  };
  await claimAs(profile, '999999@gone');
  started(launch(withLists));
  const other = spawn(shell, ['-c', 'while :; do sleep 0.2; done', 'run-live-session.sh'], {stdio:'ignore'});
  try {
    await claimAs(profile, `${other.pid}@another start`);
    started(launch(withLists));
    await claimAs(profile, identity(other.pid));
    const held = launch(withLists);
    assert.equal(held.status, 1);
    assert.match(held.stderr, new RegExp(`Another live session \\(PID ${other.pid}\\) uses the browser profile`));
    assert.doesNotMatch(held.stderr, /disk space/);
  } finally {
    other.kill('SIGKILL');
  }
  // Two, three and four starts at once on a dead claim: one at a time holds the profile, however they interleave.
  const claimLibrary = at('claim.sh');
  await writeFile(claimLibrary, section('# One launch at a time holds a profile', '# Remove a file or folder of the profile'));
  const claiming = `set -u; fail_live_session() { echo "$2" >&2; exit "$1"; }; start_is_late() { return 1; }; profile_path="$2"; vm_analyzer="$3"
profile_release_wait_seconds="$4"; source "$1"`;
  const claimer = (body, profilePath, seconds = 30) => {
    const child = spawn(shell, ['-c', `${claiming}\n${body}`, 'run-live-session.sh', claimLibrary, profilePath, analyzer, String(seconds)],
      {stdio:['ignore', 'ignore', 'pipe']});
    let said = '';
    child.stderr.on('data', chunk => { said += chunk; });
    return {child, ended:new Promise(resolve => child.on('close', status => resolve({status, said})))};
  };
  const contend = profilePath => claimer(`claim_profile || exit 1
if mkdir "$2.held" 2>/dev/null; then sleep 0.0$((RANDOM % 5)); rmdir "$2.held"; else exit 9; fi
release_profile`, profilePath).ended;
  // More rounds are for a proof by hand: 500 of each took 8 minutes on 2026-12-22.
  const rounds = Number(process.env.REB_CLAIM_ROUNDS ?? 20);
  for (const starts of [2, 3, 4]) {
    for (let round = 0; round < rounds; round += 1) {
      const contended = at(`contended-${starts}-${round}`);
      await mkdir(contended);
      await claimAs(contended, '999999@gone');
      const ends = await Promise.all(Array.from({length:starts}, () => contend(contended)));
      assert.deepEqual(ends.map(({status}) => status), Array(starts).fill(0), `${starts} starts, round ${round}: ${ends.map(({said}) => said).join('')}`);
      assert.deepEqual(await claims(contended), ['.origin-trace-launch.lock']);
    }
  }
  // Reading the claim and taking it are one step: a launch stopped between the two keeps every other out,
  // and the kernel frees the profile when it dies there.
  const stopped = at('stopped');
  await mkdir(stopped);
  await claimAs(stopped, '999999@gone');
  const between = claimer('ln() { : > "${profile_path}.between"; while :; do sleep 0.05; done; }; claim_profile', stopped);
  try {
    while (!(await exists(`${stopped}.between`))) {
      assert.equal(between.child.exitCode, null);
      await new Promise(done => setTimeout(done, 10));
    }
    const locked = await claimer('claim_profile', stopped, 1).ended;
    assert.equal(locked.status, 1, locked.said);
    assert.match(locked.said, /^Another live session uses the browser profile/);
    assert.equal(await readlink(join(stopped, '.origin-trace-launch')), '999999@gone');
  } finally {
    between.child.kill('SIGKILL');
  }
  await between.ended;
  assert.equal((await claimer('claim_profile', stopped, 1).ended).status, 0);
  // A profile whose disk or tools cannot lock is refused with what they said.
  const unlocked = claimer('vm_analyzer=broken_lock; broken_lock() { echo "Operation not supported" >&2; return 1; }; claim_profile', stopped);
  assert.match((await unlocked.ended).said, /^Could not lock .*\.origin-trace-launch\.lock \(Operation not supported\)/);
  console.log('PASS filter lists: launches on one profile take turns, a dead claim is dropped, and a held profile names its session');

  // A launcher stopped while it copies takes its copy with it, and what a killed one's copy still writes
  // into the profile does not stop the next start.
  const large = at('large lists');
  await prepare(large, '1.0.10', '||synthetic.test^\n');
  const slow = at('slow');
  await mkdir(slow);
  // Stands in for a long copy: it goes on writing into its destination until it is stopped.
  await writeFile(join(slow, 'cp'), `#!/bin/sh\neval "into=\\\${$#}"\necho $$ > '${at('copying')}'\ni=0\nwhile [ $i -lt 3000 ]; do : > "$into/f$i" 2>/dev/null; i=$((i+1)); done\nexec sleep 30\n`);
  await chmod(join(slow, 'cp'), 0o755);
  for (const signal of ['SIGTERM', 'SIGKILL']) {
    const interrupted = at(`interrupted-${signal}`);
    const settings = {REB_BRAVE_PROFILE:interrupted, REB_BRAVE_COMPONENTS:large};
    await rm(at('copying'), {force:true});
    const [argv, spawning] = options({...settings, PATH:`${slow}:${process.env.PATH}`});
    const child = spawn(shell, argv, {...spawning, stdio:'ignore'});
    const ended = new Promise(resolve => child.on('close', resolve));
    while (!(await readFile(at('copying'), 'utf8').catch(() => '')).endsWith('\n')) await new Promise(done => setTimeout(done, 20));
    const copy = Number(await readFile(at('copying'), 'utf8'));
    child.kill(signal);
    await ended;
    const running = () => { try { process.kill(copy, 0); return true; } catch { return false; } };
    try {
      if (signal === 'SIGTERM') assert.equal(running(), false, 'the copy ends with its launcher');
      started(launch(settings));
      assert.deepEqual(await readdir(join(interrupted, defaultList)), ['1.0.10']);
    } finally {
      if (running()) process.kill(copy, 'SIGKILL');
    }
  }
  console.log('PASS filter lists: a stopped or killed launcher leaves a profile the next start can use');

  // The app gives up on a start after 60 seconds and cannot say why. In a session it starts, the waits
  // share a deadline before that, and a start that reaches it says what its seconds went to.
  assert.match(launcher, /profile_release_wait_seconds - \$\{profile_waited_seconds:-0\}/, 'the two profile waits share their seconds');
  const coordinator = await readFile(join(root, 'apps/research-ui/macos/LiveSessionCoordinator.swift'), 'utf8');
  const [, polls] = coordinator.match(/for _ in 0\.\.<(\d+) \{\n\s+if let text = try\? String\(contentsOf: handshakeURL/);
  const [, seconds] = coordinator.slice(coordinator.indexOf(`0..<${polls}`)).match(/Thread\.sleep\(forTimeInterval: ([\d.]+)\)/);
  const [, startDeadline] = launcher.match(/^  start_deadline=(\d+)$/m);
  assert(Number(startDeadline) + 10 <= Number(polls) * Number(seconds), 'the launcher answers well before the app gives up');
  const appStart = settings => {
    const began = Date.now();
    const result = launch({REB_EMBEDDED_SESSION:'1', REB_SESSION_HANDSHAKE:at('handshake'), REB_SESSION_OWNER_PID:String(process.pid),
      REB_START_DEADLINE_SECONDS:'3', ...settings});
    return {...result, seconds:(Date.now() - began) / 1000};
  };
  const late = (result, cause) => {
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, cause);
    assert(result.seconds >= 2 && result.seconds < 15, `ended after ${result.seconds} s`);
  };
  await writeFile(at('bin/silent'), '#!/bin/sh\nexec sleep 60\n');
  await chmod(at('bin/silent'), 0o755);
  late(appStart({...withLists, REB_BROKER_BINARY:at('bin/silent')}),
    /REB_LIVE_SESSION_FAILURE: Event broker socket did not become ready\. The start ran out of time after \d+ seconds: (?:.*, )?[1-4] s waiting for the event broker\. See: /);
  await rm(at('copying'), {force:true});
  late(appStart({...withLists, REB_BRAVE_PROFILE:at('late copy'), PATH:`${slow}:${process.env.PATH}`}),
    /REB_LIVE_SESSION_FAILURE: The live session did not start\. The start ran out of time after \d+ seconds: (?:.*, )?[1-4] s copying the filter lists\. /);
  const copier = Number(await readFile(at('copying'), 'utf8'));
  assert.throws(() => process.kill(copier, 0), {code:'ESRCH'}, 'the copy ends with its launcher');
  // Other starts have limits of their own, and a setting can only bring the deadline forward.
  const clock = section('# The app gives up on a start 60 seconds after', '# Only one browser can hold a profile');
  const deadline = (embedded, value) => spawnSync(shell, ['-c', `set -euo pipefail; embedded_session=${embedded}; ${clock}
printf %s "$start_deadline"`], {encoding:'utf8', env:{...environment, REB_START_DEADLINE_SECONDS:value}}).stdout;
  assert.deepEqual([deadline(1, ''), deadline(0, ''), deadline(1, '99'), deadline(1, '20'), deadline(0, '20')], [startDeadline, '0', startDeadline, '20', '20']);
  console.log('PASS filter lists: a start the app is waiting for ends before the app gives up, and names what was late');

  // Only the lists Brave compiled in this session make it "loaded", and all of them.
  const wait = section('if [[ "${shields_lists_state:-off}" == loading ]]; then\n  shields_lists_state=not_confirmed', '# This launch never opens a DevTools');
  const recording = section('# Record whether Brave loaded the lists', 'broker_pid=""');
  const summary = section('shields_own_filters=""', 'if [[ "${capture_canvas_images}" == 1 ]]; then\n  echo "Canvas');
  const answer = async (engines, second, own = [0, 0], left = 45) => {
    await rm(dirname(compiled), {recursive:true, force:true});
    for (const engine of engines) await put(engine, 'compiled');
    await writeFile(at('configuration'), '{"shields_lists": {\n    "state": "loading",\n    "components": 2\n  }}');
    const result = spawnSync(shell, ['-c', `set -euo pipefail; brave_pid=$$; embedded_session=1; shields_lists_state=loading
shields_lists_version=1.0.10; profile_path="$1"; capture_configuration_path="$2"; capture_configuration_temporary="$2.tmp"
shields_custom_filters=${own[0]}; shields_subscribed_lists=${own[1]}
${clock}
start_deadline=${left}
${recording}
SECONDS=${second}; start_took "checking Brave"
${wait}
((SECONDS <= ${second} + 5)) || { echo "waited until second \${SECONDS}" >&2; exit 1; }
${summary}`, 'sh', profile, at('configuration')], {encoding:'utf8'});
    assert.equal(result.status, 0, result.stderr);
    return [JSON.parse(await readFile(at('configuration'), 'utf8')).shields_lists.state, result.stdout];
  };
  // However late the launch comes to this wait, it ends by the deadline, and it looks at least once.
  for (const second of [0, 44, 55]) assert.equal((await answer([compiled, compiledOthers], second))[0], 'loaded', `${second}`);
  assert.match((await answer([compiled, compiledOthers], 0))[1], /^Shields filter lists: on, default list 1\.0\.10;/);
  assert.match((await answer([compiled, compiledOthers], 0, [3, 1]))[1],
    /^Shields filter lists: on, default list 1\.0\.10 and the profile's own \(custom filters: 3, subscribed lists: 1\);/);
  // Brave compiles in two groups. One of them without the other is not the lists of this session.
  for (const engines of [[], [compiled], [compiledOthers]]) {
    const [unconfirmed, doubts] = await answer(engines, 43);
    assert.equal(unconfirmed, 'not_confirmed');
    assert.match(doubts, /^Shields filter lists: not confirmed;.* The start took 43 s checking Brave, [2-3] s waiting for Brave to compile the filter lists$/m);
  }
  assert.equal((await answer([], 55))[0], 'not_confirmed');
  assert.doesNotMatch(launcher, /as (?:in )?the official Brave/);
  // The updater never reaches Brave's server, with lists or without.
  const switches = section('if [[ "${shields_lists_state:-off}" == loading ]]; then\n  brave_arguments+=', 'if [[ ${#native_js_flags[@]} -gt 0 ]]; then\n  brave_arguments+=');
  const passed = state => spawnSync(shell, ['-c', `set -eu; brave_arguments=(); shields_lists_state=${state}; ${switches}
printf '%s' "\${brave_arguments[*]}"`], {encoding:'utf8'}).stdout;
  assert.equal(passed('off'), '--disable-component-update');
  assert.equal(passed('loading'), '--component-updater=url-source=http://127.0.0.1:9/');
  console.log('PASS filter lists: recorded as loaded only once Brave compiled them, the summary promises nothing more, and the updater stays off the network');
} finally {
  await rm(folder, {recursive:true, force:true});
}
