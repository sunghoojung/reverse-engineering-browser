// Serves the pages of this folder on loopback, opens one in a browser with a new
// profile, and writes the dumps it sends to a folder.
//
//   node tools/global-shape/collect.mjs --browser PATH --out DIR
//        [--page bare|full] [--session low|default] [--isolated] [--insecure] [--constants]
//
// --session runs the browser through scripts/run-live-session.sh with the least
// or the default capture; without it the browser starts alone. --isolated serves
// the pages cross-origin isolated. --insecure opens them under a name that is no
// secure context, which only a browser started alone can be told. --constants
// is for a replay: it keeps the numbers of the interfaces, and adds the objects
// whose interfaces have no name on the global, such as the WebGL extensions of
// this machine.
//
// browser.json says which browser the dumps are of: the CDHash of its app, which a
// packed replay program is checked against (tools/package-replay-program.py).
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const folder = dirname(fileURLToPath(import.meta.url));
const repository = resolve(folder, '../..');
const { values: options } = parseArgs({ options: {
  browser: { type: 'string' }, out: { type: 'string' }, page: { type: 'string', default: 'bare' },
  session: { type: 'string' }, isolated: { type: 'boolean' }, insecure: { type: 'boolean' },
  constants: { type: 'boolean' },
} });
const expected = { bare: ['bare'], full: ['full', 'frame', 'blank', 'worker', 'shared-worker', 'service-worker',
  'audio-worklet', 'late', 'facts'] }[options.page];
if (options.insecure && options.page === 'full') {
  // A service worker and an audio worklet need a secure context.
  for (const name of ['service-worker', 'audio-worklet']) expected.splice(expected.indexOf(name), 1);
}
if (!options.browser || !options.out || !expected || (options.session && !['low', 'default'].includes(options.session)) ||
    (options.session && options.insecure)) {
  console.error('Usage: see the first lines of tools/global-shape/collect.mjs');
  process.exit(2);
}
// Each address and the files its answer is made of.
const pages = { '/walk.js': ['walk.js'], '/report.js': ['pages/report.js'], '/worker.js': ['pages/worker.js'],
  '/audio-worklet.js': ['walk.js', 'pages/report.js', 'pages/audio-worklet.js'],
  '/bare.html': ['pages/bare.html'], '/full.html': ['pages/full.html'], '/frame.html': ['pages/frame.html'] };
const largestDump = 64 * 1024 * 1024;

// The hash is null for a browser that is in no signed app.
const app = resolve(options.browser).match(/^.*\.app(?=\/)/)?.[0] ?? options.browser;
const signature = spawnSync('codesign', ['-dvvv', app], { encoding: 'utf8' }).stderr ?? '';
const cdhash = signature.match(/^CDHash=([0-9a-f]{40})$/m)?.[1] ?? null;

mkdirSync(options.out, { recursive: true });
rmSync(join(options.out, 'browser.json'), { force: true });
const missing = new Set(expected);
let finish;
const finished = new Promise((done) => { finish = done; });
const server = createServer((request, response) => {
  const [path, milliseconds] = request.url.split('?');
  if (options.isolated) {
    response.setHeader('Cross-Origin-Opener-Policy', 'same-origin');
    response.setHeader('Cross-Origin-Embedder-Policy', 'require-corp');
  }
  response.setHeader('Cache-Control', 'no-store');
  const name = path === '/facts' ? 'facts' : path.startsWith('/dump/') ? path.slice(6) : null;
  if (request.method === 'POST' && expected.includes(name)) {
    const parts = [];
    let size = 0;
    request.on('data', (part) => {
      size += part.length;
      if (size > largestDump) request.destroy();
      else parts.push(part);
    });
    request.on('end', () => {
      const body = Buffer.concat(parts);
      JSON.parse(body);
      writeFileSync(join(options.out, `${name}.json`), body);
      response.end('ok');
      console.log(`${name}: ${size} bytes${milliseconds ? `, walked in ${milliseconds} ms` : ''}`);
      missing.delete(name);
      if (missing.size === 0) finish();
    });
  } else if (request.method === 'GET' && path in pages) {
    response.setHeader('Content-Type', path.endsWith('.js') ? 'text/javascript' : 'text/html; charset=utf-8');
    const text = pages[path].map((name) => readFileSync(join(folder, name), 'utf8')).join('');
    response.end(options.constants
      ? text.replace('const forReplay = false;', 'const forReplay = true;') : text);
  } else {
    response.statusCode = 404;
    response.end();
  }
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');

const scratch = mkdtempSync(join(tmpdir(), 'reb-global-shape-'));
const profile = join(scratch, 'profile');
const flags = [`--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check', '--use-mock-keychain'];
if (options.insecure) flags.push('--host-resolver-rules=MAP shape.test 127.0.0.1');
const host = options.insecure ? 'shape.test' : '127.0.0.1';
const url = `http://${host}:${server.address().port}/${options.page}.html`;
const log = openSync(join(options.out, 'browser.log'), 'w');
const low = { REB_CAPTURE_CATEGORY_MASK: '1', REB_NATIVE_QUIET_MODE: '0', REB_NATIVE_WASM_DISPATCH: '0',
  REB_NATIVE_WASM_CALL_INDIRECT: '0', REB_NATIVE_REQUEST_STACKS: '0', REB_CAPTURE_CANVAS_IMAGES: '0',
  REB_CAPTURE_REQUEST_CONTENT: '0', REB_CONSOLE_DOCUMENT_START: '0' };
const plain = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('REB_')));
const browser = options.session
  ? spawn(join(repository, 'scripts/run-live-session.sh'), { stdio: ['ignore', log, log], env: {
    ...plain, REB_BRAVE_BINARY: options.browser, REB_BRAVE_PROFILE: profile,
    REB_LIVE_SESSION_ROOT: join(scratch, 'sessions/live'), REB_ACTIVE_ENDPOINT_FILE: join(scratch, 'endpoint'),
    REB_OPEN_COMMAND: '/usr/bin/true', REB_ORIGIN_TRACE_APP: scratch,
    ...(options.session === 'low' ? low : {}),
  } })
  : spawn(options.browser, [...flags, 'about:blank'], { stdio: ['ignore', log, log] });
let ended = false;
browser.on('exit', () => { ended = true; });
const pause = (milliseconds) => new Promise((done) => setTimeout(done, milliseconds));
const until = async (ready, seconds, what) => {
  for (const end = Date.now() + seconds * 1000; !ready(); await pause(100)) {
    if (ended) throw new Error(`The browser ended before ${what}; see ${options.out}/browser.log`);
    if (Date.now() > end) throw new Error(`${seconds} seconds passed before ${what}`);
  }
};
const opened = () => lstatSync(join(profile, 'SingletonLock'), { throwIfNoEntry: false }) !== undefined;
try {
  await until(opened, 180, 'it opened its profile');
  await pause(2000);
  // A second start with the same profile hands the address to the first.
  spawn(options.browser, [...flags, url], { stdio: 'ignore' });
  let done = false;
  finished.then(() => { done = true; });
  await until(() => done, 180, `the page sent ${[...missing].join(', ')}`);
  // Last, so that it stands only beside dumps that are all of this browser.
  writeFileSync(join(options.out, 'browser.json'), `${JSON.stringify({ app_cdhash: cdhash })}\n`);
} finally {
  if (!ended) {
    browser.kill('SIGTERM');
    const killer = setTimeout(() => browser.kill('SIGKILL'), 60000);
    await once(browser, 'exit');
    clearTimeout(killer);
  }
  server.close();
  server.closeAllConnections();
  if (existsSync(scratch)) rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
}
