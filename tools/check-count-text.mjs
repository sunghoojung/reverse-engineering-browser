// Counts in interface text: the shared helper, and a read of every UI script
// for a count written straight before a plural, which says "1 frames" for one.
import assert from 'node:assert/strict';
import {readFileSync, readdirSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import {countTextSource} from './count-text-source.mjs';

const {countText, countWord} = runInNewContext(`${countTextSource};({countText, countWord})`);
assert.equal(countText(1, 'frame'), '1 frame');
assert.equal(countText(0, 'frame'), '0 frames');
assert.equal(countText(12000, 'entry', 'entries'), '12,000 entries');
assert.equal(countText(1n, 'record is', 'records are'), '1 record is');
assert.equal(countText('1', 'record'), '1 record');
assert.equal(countText('18446744073709551615', 'record'), '18,446,744,073,709,551,615 records', 'decimal digits stay exact');
assert.equal(countText('unknown', 'row'), 'unknown rows');
assert.equal(countWord(1, 'has', 'have') + countWord(2, 'has', 'have'), 'hashave');

// Words that end in s and follow a value without counting it: verbs, units and
// names. A word missing here is either a count to fix or a new such word.
const notCounted = new Set(('is was has as its this does needs shows opens uses maps lies names comes lays starts holds reads makes installs follows ends matches means ' +
  'ns ms us bits seconds pixels canvas class access process address status unless across always cross-scope ambiguous').split(' '));
// A value before one of these words is not what the plural counts.
const joining = new Set(('a an and as at but by did for from gave had in into is its must no not of on only or over per some than the their this to via was with without').split(' '));
// A count that can never be one.
const never = /^(?:[A-Z][A-Z_]*\b|limits\.|debuggerCount\((?:1024|DEBUGGER_SIDEBAR)|graphLayoutClient\.AUTOMATIC|AUTOMATIC\.)/;
// Values that are no count, counts above one by the branch they stand in, and
// abbreviations.
const allowed = new Set(['${window} events', '${window} evidence events', '${count.toLocaleString()} ins', '${maxBytes} bytes', '${kind} executions',
  "${parts.join(' and ') || 'by 0'} points", '${Math.floor(outputCharacters / 1e6)} million characters', '${blockGraphRatio(ratio.width)} times',
  '${blockGraphRatio(ratio.height)} times', '${names} sections', "${side==='left'?'Left':'Right'} limitations", '${rangeRead.label} records',
  '${read.label} records', '${step.event.sequence_number} records', '${coverage.parent_depth_limit} parent steps',
  "${segment.kind === 'microtask' ? 32 : 256} frames", '${link.count} clients', '${link.count} tabs', '${model.limits.catalog.toLocaleString()} sources',
  "${files(coverage.with_lone_surrogates_count, 'file holds', 'files hold')} lone surrogates", '${bytes(totals.sizes.resources)} resources',
  '${kind.toLowerCase()} parts', '${name} cells', '${label} pages',
  '${kind} headers']);
const ui = new URL('../apps/research-ui/', import.meta.url), found = [];
for (const name of readdirSync(ui).filter(name => name.endsWith('.js'))) {
  const source = readFileSync(new URL(name, ui), 'utf8');
  for (const match of source.matchAll(/\$\{((?:[^`{}]|\{[^`{}]*\})*)\} ((?:[a-z][a-z-]* ){0,3}?)([a-z][a-z-]*s|[A-Z]{2,}s)\b/g)) {
    const [text, value, before, noun] = match;
    if (notCounted.has(noun) || before.trim().split(' ').some(word => joining.has(word) || notCounted.has(word))) continue;
    if (/countText|countWord|[cC]ounted\(|=== 1\b/.test(value) || never.test(value) || allowed.has(text)) continue;
    found.push(`${name}:${source.slice(0, match.index).split('\n').length}: ${text}`);
  }
}
assert.deepEqual(found, [], 'write a count and its word with countText(count, one, many)');
console.log('PASS counts in interface text: one, many, exact digits, and no UI script writes a count straight before a plural');
