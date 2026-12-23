// The Origin Trace evidence models as one source, for checks that run the
// shipped validators and projections outside the page. index.html loads
// evidence_models.js and its evidence_models_*.js parts as classic scripts in
// one shared scope, so a check reads them in that order and calls each name
// wherever its part defines it. count_text.js, which they call, comes first.
//
// Joined, a function declaration is hoisted across part boundaries, so a part
// that calls a later part's function while loading still works here and fails
// in the page. native-only-check runs every shipped script on its own, in
// index.html order, and is what covers load order.
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {countTextSource} from './count-text-source.mjs';

const repository = fileURLToPath(new URL('..', import.meta.url));

// The names of Chromium's enum values alone, for a check that runs a Traffic
// script without the models.
export const chromiumNamesSource = readFileSync(join(repository, 'apps/research-ui/evidence_models_chromium.js'), 'utf8');

// Paths of the evidence model scripts in their index.html load order. `root`
// is a repository checkout, as a path or a file URL. A script tag that names
// an evidence model must be exactly <script src="NAME">, so that tag order is
// load order: an added attribute such as defer or async would change it, and
// any other spelling is rejected rather than skipped. evidence_models.js comes
// first. tests/research_ui/ui_test_support.py applies the same rule.
export function evidenceModelScripts(root = repository) {
  const ui = join(root instanceof URL ? fileURLToPath(root) : root, 'apps/research-ui');
  const html = readFileSync(join(ui, 'index.html'), 'utf8').replace(/<!--[\s\S]*?-->/g, '');
  const names = [];
  for (const [tag] of html.matchAll(/<script\b[^>]*>/gi)) {
    if (!/evidence_models/i.test(tag)) continue;
    const plain = /^<script src="(evidence_models(?:_[a-z0-9_]+)?\.js)">$/.exec(tag);
    if (!plain) throw new Error(`index.html must load an evidence model with a plain script tag, not ${tag}`);
    names.push(plain[1]);
  }
  if (names[0] !== 'evidence_models.js') throw new Error('index.html must load evidence_models.js before its parts');
  return names.map(name => join(ui, name));
}

export function evidenceModelsSource(root = repository) {
  return [countTextSource, ...evidenceModelScripts(root).map(path => readFileSync(path, 'utf8'))].join('\n');
}
