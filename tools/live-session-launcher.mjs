// The live session launcher is scripts/run-live-session.sh and the parts it
// sources from scripts/live-session/, in order, in one shell. Checks that read
// or slice the launcher's text read it here: the entry with each part inlined
// where the entry sources it, without the part's header, which is the program
// bash runs. Run as a script, this prints that text; with --shellcheck, make
// lint checks it whole, which follows variables from one part to the next.
import {spawnSync} from 'node:child_process';
import {readFile} from 'node:fs/promises';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const sourceLine = /^source "\$\{live_session_parts\}\/([a-z-]+\.sh)"$/gm;

// The parts the entry sources, in order.
export async function liveSessionLauncherParts(directory = root) {
  const entry = await readFile(join(directory, 'scripts/run-live-session.sh'), 'utf8');
  return [...entry.matchAll(sourceLine)].map(match => match[1]);
}

// A part's header is its leading comment block, up to the first blank line:
// the shellcheck directive and what the part does. Nothing in it runs.
function withoutHeader(name, text) {
  const end = text.indexOf('\n\n');
  if (end < 0 || !text.slice(0, end).split('\n').every(line => line.startsWith('#'))) {
    throw new Error(`scripts/live-session/${name} must open with a comment header and a blank line`);
  }
  return text.slice(end + 2).replace(/\n$/, '');
}

export async function readLiveSessionLauncher(directory = root) {
  const entry = await readFile(join(directory, 'scripts/run-live-session.sh'), 'utf8');
  const parts = new Map();
  for (const name of await liveSessionLauncherParts(directory)) {
    parts.set(name, withoutHeader(name, await readFile(join(directory, 'scripts/live-session', name), 'utf8')));
  }
  if (parts.size === 0) throw new Error('scripts/run-live-session.sh sources no live-session part');
  const launcher = entry.replace(sourceLine, (_, name) => parts.get(name));
  // A part sourced in any other form (`.`, indented, with a trailing comment)
  // would stay a source line here, and a check would read a launcher missing
  // that part.
  const left = launcher.split('\n').find(line => /^\s*(source|\.)\s/.test(line));
  if (left) throw new Error(`the live launcher sources a part this reader cannot inline: ${left.trim()}`);
  return launcher;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const launcher = await readLiveSessionLauncher();
  if (process.argv.includes('--shellcheck')) {
    const result = spawnSync('shellcheck', ['-'], {input: launcher, stdio: ['pipe', 'inherit', 'inherit']});
    if (result.error) throw result.error;
    if (result.status !== 0) {
      console.error('Line numbers are in the launcher with its parts inlined: node tools/live-session-launcher.mjs');
    }
    process.exit(result.status ?? 1);
  }
  process.stdout.write(launcher);
}
