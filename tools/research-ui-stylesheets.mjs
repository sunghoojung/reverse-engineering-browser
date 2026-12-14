// The research UI's stylesheets as the shipped page applies them: every file
// index.html links, read in its link order and joined. A rule a check reads is
// found wherever it lives in the cascade, a lookup by first occurrence finds
// what the page applies first, and a check that a rule is gone covers every
// stylesheet the page loads.
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const shippedUi = fileURLToPath(new URL('../apps/research-ui/', import.meta.url));

// The stylesheets index.html links, in link order. Attributes may come in any
// order and the tag may be self-closing. Every <link> must be the icon or a
// local stylesheet, so that no sheet drops out of the checks unnoticed.
function linkedStylesheets(html) {
  const tags = html.replace(/<!--[\s\S]*?-->/g, '').match(/<link\b(?:"[^"]*"|'[^']*'|[^"'>])*>/gi) ?? [];
  return tags.flatMap(tag => {
    const attributes = Object.fromEntries([...tag.matchAll(/\s([^\s"'/=>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?/g)]
      .map(([, name, double, single, bare]) => [name.toLowerCase(), double ?? single ?? bare ?? '']));
    if (attributes.rel === 'icon') return [];
    if (attributes.rel !== 'stylesheet' || !/^[\w-]+\.css$/.test(attributes.href ?? '')) {
      throw new Error(`index.html may link only its icon and local stylesheets, not ${tag}`);
    }
    return [attributes.href];
  });
}

export async function readResearchUiStylesheets(ui = shippedUi) {
  const names = linkedStylesheets(await readFile(join(ui, 'index.html'), 'utf8'));
  if (!names.includes('app.css')) throw new Error('index.html must link app.css');
  return (await Promise.all(names.map(name => readFile(join(ui, name), 'utf8')))).join('\n');
}
