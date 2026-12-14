// The Origin Trace evidence models as one source, for checks that run the
// shipped validators and projections outside the page. index.html loads
// evidence_models.js and its evidence_models_*.js parts as classic scripts in
// one shared scope, so a check reads them in that order and calls each name
// wherever its part defines it.
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const repository = fileURLToPath(new URL('..', import.meta.url));

// Paths of the evidence model scripts in their index.html load order. `root`
// is a repository checkout, as a path or a file URL.
export function evidenceModelScripts(root = repository) {
  const ui = join(root instanceof URL ? fileURLToPath(root) : root, 'apps/research-ui');
  const html = readFileSync(join(ui, 'index.html'), 'utf8');
  const names = [...html.matchAll(/<script src="(evidence_models(?:_[a-z0-9_]+)?\.js)"><\/script>/g)].map(match => match[1]);
  if (names[0] !== 'evidence_models.js') throw new Error('index.html must load evidence_models.js before its parts');
  return names.map(name => join(ui, name));
}

export function evidenceModelsSource(root = repository) {
  return evidenceModelScripts(root).map(path => readFileSync(path, 'utf8')).join('\n');
}
