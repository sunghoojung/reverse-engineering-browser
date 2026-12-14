// The live session launcher is scripts/run-live-session.sh and the parts it
// sources from scripts/live-session/, in order, in one shell. Checks that read
// or slice the launcher's text read it here: the entry with each part inlined
// where the entry sources it, without the part's header, which is the program
// bash runs.
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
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
  return entry.replace(sourceLine, (_, name) => parts.get(name));
}

