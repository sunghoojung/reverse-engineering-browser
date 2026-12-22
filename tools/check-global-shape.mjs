// The walker and the comparison of tools/global-shape, without a browser: small
// realms of Node's vm module stand for pages.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { compareShapes } from './global-shape/compare.mjs';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const walker = read('global-shape/walk.js');
const page = `
  let calls = 0;
  class Node { get secret() { calls++; return 'a page value'; } }
  Object.defineProperty(Node, 'ELEMENT_NODE', { value: 1, enumerable: true });
  Object.defineProperty(Node.prototype, Symbol.toStringTag, { value: 'Node', configurable: true });
  Object.defineProperty(globalThis, 'Node', { value: Node, configurable: true, writable: true });
  Object.defineProperty(globalThis, 'document', { get() { return shared; }, enumerable: true });
  Object.defineProperty(globalThis, 'refused', { get() { throw new TypeError('no'); } });
  const shared = new Node();
  globalThis['@odd'] = 'machine-value-123';
`;
const dumpOf = (extra = '', options = '{}') => {
  const text = runInNewContext(`${page}${extra}\n${walker}
    const dump = describeGlobalShape(globalThis, Object.assign({ getters: ['document', 'refused'] }, ${options}));
    JSON.stringify([dump, calls])`);
  const [dump, calls] = JSON.parse(text);
  assert.equal(calls, 0, 'The walk called a getter it was not told to call');
  return dump;
};

const first = dumpOf();
assert.equal(first.schema, 'reb-global-shape-v1');
assert.deepEqual(first, dumpOf(), 'Two fresh realms differ');
assert.equal(compareShapes(first, first).differences.length, 0);
const text = JSON.stringify(first);
for (const value of ['a page value', 'machine-value-123']) assert(!text.includes(value), `The dump holds ${value}`);
for (const name of ['describeGlobalShape', 'ELEMENT_NODE', '@@odd']) {
  assert.equal(text.includes(`"${name}"`), name !== 'describeGlobalShape', name);
}
assert.equal(first.objects[first.roots.document][0], 'Node');
assert.equal(first.roots.refused, 'TypeError');
const constant = (dump) => {
  for (const [, , , , properties] of dump.objects) {
    const at = properties.indexOf('ELEMENT_NODE');
    if (at >= 0) return properties[at + 2];
  }
  return null;
};
assert.equal(constant(first).length, 2);
assert.equal(constant(dumpOf('', '{ constants: true }'))[2], '1');

// Each kind of difference is named by the way to it, and nothing else is.
const differences = (extra) => compareShapes(first, dumpOf(extra)).differences.map(({ path, what }) => `${path}: ${what}`);
assert.deepEqual(differences('globalThis.added = {};'), ['global.added: only right']);
assert.deepEqual(differences('delete globalThis.WeakSet;').slice(0, 1), ['global.WeakSet: only left']);
assert.deepEqual(differences("Object.defineProperty(Node.prototype, 'secret', { enumerable: true });"),
  ['global.Node.prototype.secret: attributes']);
assert.deepEqual(differences('const kept = Node.prototype.constructor; delete Node.prototype.constructor;' +
  "Object.defineProperty(Node.prototype, 'constructor', { value: kept, writable: true, configurable: true });"),
['global.Node.prototype: order']);
assert(differences('Math.max = Math.min;').includes('global.Math.min: identity'));
assert.deepEqual(differences('Object.setPrototypeOf(Node.prototype, null);'),
  ['global.Node.prototype.[[Prototype]]: object']);
assert.deepEqual(differences('Object.preventExtensions(Node);'), ['global.Node: flags']);

// The V8 test walks its own small embedder with the same text.
const patch = read('../browser/integration/brave/patches/v8/0036-replay-a-page-on-a-global-from-a-dump.patch');
const added = patch.split('\n').filter((line) => line.startsWith('+')).map((line) => line.slice(1)).join('\n');
assert(added.includes(`const char kWalker[] = R"JS(\n${walker})JS";`),
  'V8 patch 0036 holds another walker than tools/global-shape/walk.js');
console.log(`Global shape: ${first.objects.length} objects of a small realm walked, compared and kept in step with V8 patch 0036`);
