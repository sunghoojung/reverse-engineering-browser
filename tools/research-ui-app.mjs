// The Origin Trace application script, read the way the page runs it.
// app.js is split by feature into classic scripts that share one global
// scope. Checks that extract production functions or sections by text read
// the parts joined in the order index.html loads them, so an extraction does
// not depend on which file now holds a function.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {readFile} from 'node:fs/promises';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

// Load order: feature scripts that only declare functions, constants, state
// and startup steps, then app.js, which runs startup.
export const researchUiAppFiles = Object.freeze([
  'fingerprint_canvas.js',
  'fingerprint_view.js',
  'vm_lab_sections.js',
  'vm_lab_workspace.js',
  'vm_lab.js',
  'traffic_list.js',
  'traffic_requests.js',
  'traffic_selection.js',
  'request_inspector.js',
  'origin_trace_view.js',
  'api_collection.js',
  'local_analyst.js',
  'local_analyst_view.js',
  'decoder_tools.js',
  'local_analyst_actions.js',
  'source_catalog.js',
  'source_window.js',
  'source_content.js',
  'source_deobfuscation.js',
  'source_loading.js',
  'evidence_poll.js',
  'screen_controls.js',
  'app_start.js',
  'app.js',
]);

const repository = fileURLToPath(new URL('..', import.meta.url));

// The parts a given index.html loads, in its order: every file above, or app.js
// alone for a ref from before the split. Any other set means a part's script tag
// is gone or spelled differently, which would drop its code from the checks.
export function researchUiAppParts(html) {
  const present = researchUiAppFiles.filter(name => html.includes(`<script src="${name}"></script>`));
  if (present.join() !== 'app.js') {
    assert.deepEqual(present, [...researchUiAppFiles], 'index.html must load every application script, or app.js alone');
  }
  const positions = present.map(name => html.indexOf(`<script src="${name}"></script>`));
  assert.deepEqual([...positions].sort((a, b) => a - b), positions, 'index.html loads the application scripts out of order');
  return present;
}

// root is the repository checkout to read, this one by default.
export async function readResearchUiApp(root = repository) {
  const ui = join(root, 'apps/research-ui');
  const parts = researchUiAppParts(await readFile(join(ui, 'index.html'), 'utf8'));
  return (await Promise.all(parts.map(name => readFile(join(ui, name), 'utf8')))).join('');
}

export function readResearchUiAppSync(root = repository) {
  const ui = join(root, 'apps/research-ui');
  const parts = researchUiAppParts(readFileSync(join(ui, 'index.html'), 'utf8'));
  return parts.map(name => readFileSync(join(ui, name), 'utf8')).join('');
}

// The application script at a git ref, for before-and-after comparisons.
export function researchUiAppAt(ref) {
  const show = name => execFileSync('git', ['show', `${ref}:apps/research-ui/${name}`], {encoding: 'utf8', maxBuffer: 8 * 1024 * 1024});
  return researchUiAppParts(show('index.html')).map(show).join('');
}
