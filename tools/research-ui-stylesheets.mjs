// The research UI's stylesheets as the shipped page applies them: every file
// index.html links, read in its link order and joined. A rule a check reads is
// found wherever it lives in the cascade, a lookup by first occurrence finds
// what the page applies first, and a check that a rule is gone covers every
// stylesheet the page loads.
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const shippedUi = fileURLToPath(new URL('../apps/research-ui/', import.meta.url));

export async function readResearchUiStylesheets(ui = shippedUi) {
  const html = await readFile(join(ui, 'index.html'), 'utf8');
  const names = [...html.matchAll(/<link rel="stylesheet" href="([^"]+)">/g)].map(match => match[1]);
  if (!names.includes('app.css')) throw new Error('index.html must link app.css');
  return (await Promise.all(names.map(name => readFile(join(ui, name), 'utf8')))).join('\n');
}
