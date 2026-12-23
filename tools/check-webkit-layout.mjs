#!/usr/bin/env node
// Layout as WebKit computes it, without the packaged app, Xcode or the screen.
// An offscreen WebKit view (webkit-layout/host.swift) opens the UI of this tree
// from its own backend, over the evidence of the rendered UI tests, and
// webkit-layout/cases.js judges it with the probes of those tests. It takes no
// focus, so it can run while somebody uses the machine. It has no native input:
// clicks, keys and focus rings stay with make rendered-ui-check.
import assert from 'node:assert/strict';
import {execFileSync, spawn} from 'node:child_process';
import {existsSync, statSync} from 'node:fs';
import {mkdir, mkdtemp, readFile, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildEvidence} from './origin-trace-rendered-ui/evidence-fixture.mjs';

const usage = `usage: node tools/check-webkit-layout.mjs --backend <origin-trace-backend> [--case <name>]... [--scrollbars <kind>] [--session <folder>] [--ui <folder>]
  --case        screens, widths, console, messages, traffic-end, vm-fold, vm-live or vm-states; all of them without it
  --scrollbars  always (they take width, as on a Mac with a mouse and in CI) or overlay; each case's own without it
  --session     a session folder to open in place of the fixture (its files are only read)
  --ui          the UI to serve, apps/research-ui without it: an older one shows what a check finds in it`;
const root = fileURLToPath(new URL('..', import.meta.url));
const SCROLLBARS = {always: 'Always', overlay: 'WhenScrolling'};
// A scrollbar that takes width can be right both there and gone, so whether a
// kept layout equals a fresh one is only asked without them.
const CASES = {screens: ['always', 'overlay'], widths: ['overlay'], console: ['always', 'overlay'], messages: ['always', 'overlay'],
  'traffic-end': ['always', 'overlay'], 'vm-fold': ['always', 'overlay'], 'vm-live': ['always', 'overlay'], 'vm-states': ['always', 'overlay']};
const options = {cases: [], scrollbars: Object.keys(SCROLLBARS), ui: join(root, 'apps/research-ui')};
for (let args = process.argv.slice(2); args.length; args = args.slice(2)) {
  const [name, value] = args;
  assert(value !== undefined && ['--backend', '--case', '--scrollbars', '--session', '--ui'].includes(name), usage);
  if (name === '--case') { assert(Object.hasOwn(CASES, value), usage); options.cases.push(value); }
  else if (name === '--scrollbars') { assert(Object.hasOwn(SCROLLBARS, value), usage); options.scrollbars = [value]; }
  else options[name.slice(2)] = resolve(value);
}
assert(options.backend, usage);
assert.equal(process.platform, 'darwin', 'This check needs the WebKit of macOS');

const golden = {guestStore: join(root, 'build/native-golden/guest-evidence'), dispatchStore: join(root, 'build/native-golden/wasm-evidence'),
  observedStore: join(root, 'build/vm-observed-evidence')};
const sources = options.session ? ['events.jsonl', 'artifacts'].map(name => join(options.session, name))
  : [join(root, 'build/sessions/demo.jsonl'), ...Object.values(golden).map(store => join(store, 'manifest.jsonl'))];
for (const path of [options.backend, ...sources]) assert(existsSync(path), `Missing ${path}; make webkit-layout-check builds what this check reads`);

const report = join(root, 'build/webkit-layout');
await mkdir(report, {recursive: true});
const host = join(report, 'host'), hostSource = join(root, 'tools/webkit-layout/host.swift');
if (!existsSync(host) || statSync(host).mtimeMs < statSync(hostSource).mtimeMs) {
  execFileSync('xcrun', ['swiftc', '-parse-as-library', '-O', hostSource, '-o', host], {stdio: 'inherit'});
}

const temporary = await mkdtemp(join(tmpdir(), 'reb-webkit-layout-'));
const children = new Set();
const start = (command, args, stdio) => {
  const child = spawn(command, args, {cwd: temporary, stdio});
  children.add(child); child.once('exit', () => children.delete(child));
  return child;
};

async function serve() {
  const stores = options.session ? {store: join(options.session, 'events.jsonl'), traceStore: join(options.session, 'origin-trace.jsonl'),
    signalStore: join(options.session, 'request-signals.jsonl'), artifacts: join(options.session, 'artifacts')}
    : await buildEvidence({root: join(temporary, 'evidence'), sessions: join(root, 'build/sessions'), ...golden});
  const endpoint = join(temporary, 'endpoint');
  const backend = start(options.backend, ['--host', '127.0.0.1', '--port', '0', '--endpoint-file', endpoint, '--ui-directory', options.ui,
    '--store', stores.store, '--trace-store', stores.traceStore, '--signal-store', stores.signalStore, '--artifacts', stores.artifacts,
    '--api-collection', stores.apiCollection ?? join(temporary, 'collection.json'), '--local-analyst', stores.localAnalyst ?? join(temporary, 'analyst.json'),
    '--js-invocation-site-store', stores.invocationSites ?? join(temporary, 'sites.json')], 'ignore');
  for (const end = Date.now() + 60000; Date.now() < end; await new Promise(done => setTimeout(done, 50))) {
    assert.equal(backend.exitCode, null, 'The backend stopped during startup');
    const text = await readFile(endpoint, 'utf8').catch(() => '');
    if (text.trim()) return text.trim();
  }
  throw Error('The backend did not start');
}

const probes = await readFile(join(root, 'tools/origin-trace-rendered-ui/probes.js'), 'utf8');
const cases = await readFile(join(root, 'tools/webkit-layout/cases.js'), 'utf8');

async function run(name, scrollbars, url) {
  const script = join(temporary, `${name}-${scrollbars}.js`);
  await writeFile(script, `${probes}\n${cases}\nreturn JSON.stringify(await layoutCases[${JSON.stringify(name)}]());\n`);
  const child = start(host, [`${url}/?native=1&canvas_images=0&request_content=1`, script, '1180', '790', report, SCROLLBARS[scrollbars]], ['ignore', 'pipe', 'pipe']);
  let output = '', errors = '';
  child.stdout.on('data', chunk => { output += chunk; });
  child.stderr.on('data', chunk => { errors += chunk; });
  const timer = setTimeout(() => child.kill('SIGKILL'), 20 * 60 * 1000);
  const code = await new Promise((done, fail) => { child.once('close', done); child.once('error', fail); });
  clearTimeout(timer);
  assert.equal(code, 0, `${name} did not finish: ${errors.trim() || 'stopped after 20 minutes'}`);
  return JSON.parse(output.trim().split('\n').at(-1));
}

const jobs = (options.cases.length ? options.cases : Object.keys(CASES)).flatMap(name =>
  CASES[name].filter(scrollbars => options.scrollbars.includes(scrollbars)).map(scrollbars => ({name, scrollbars})));
assert(jobs.length, 'No case runs with those scrollbars');
let failed = 0;
try {
  const url = await serve();
  for (const {name, scrollbars} of jobs) {
    const {faults, looked} = await run(name, scrollbars, url), what = `WebKit layout, ${name}, scrollbars ${scrollbars}`;
    if (!faults.length) { console.log(`PASS ${what}: ${looked}`); continue; }
    failed += 1;
    const list = join(report, `${name}-${scrollbars}.txt`);
    await writeFile(list, `${faults.join('\n')}\n`);
    console.log(`FAIL ${what}: ${faults.length} faults in ${looked}`);
    for (const fault of faults.slice(0, 40)) console.log(`  ${fault}`);
    if (faults.length > 40) console.log(`  and ${faults.length - 40} more, all in ${list}`);
  }
} finally {
  for (const child of children) child.kill();
  await rm(temporary, {recursive: true, force: true});
}
process.exitCode = failed ? 1 : 0;
