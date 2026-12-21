// Compares two dumps of walk.js. The numbers of a dump follow the order of the
// walk, so one more object early renumbers the rest. Two dumps are therefore
// walked together from their roots, and an object is named by the way to it.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const step = (path, key) => key[0] === '@' && key[1] !== '@' ? `${path}[${key.slice(1)}]`
  : `${path}.${key[0] === '@' ? key.slice(1) : key}`;

export function compareShapes(left, right) {
  const differences = [];
  const rightOf = new Map();
  const leftOf = new Map();
  const queue = [];
  const differ = (path, what, was, is) => differences.push({ path, what, left: was, right: is });
  const pair = (path, a, b) => {
    if (a === null || b === null) {
      if (a !== b) differ(path, 'object', a !== null, b !== null);
      return;
    }
    if (!rightOf.has(a) && !leftOf.has(b)) {
      rightOf.set(a, b);
      leftOf.set(b, a);
      queue.push([path, a, b]);
    } else if (rightOf.get(a) !== b) {
      differ(path, 'identity', 'another object', 'another object');
    }
  };
  const compareValue = (path, a, b) => {
    if (typeof a === 'number' && typeof b === 'number') {
      pair(path, a, b);
    } else if (Array.isArray(a) && Array.isArray(b) && a[0] === 'get' && b[0] === 'get') {
      pair(`get ${path}`, a[1], b[1]);
      pair(`set ${path}`, a[2], b[2]);
    } else if (JSON.stringify(a) !== JSON.stringify(b)) {
      differ(path, 'value', typeof a === 'number' ? 'object' : a, typeof b === 'number' ? 'object' : b);
    }
  };
  const properties = (list) => {
    const found = new Map();
    for (let at = 0; at < list.length; at += 3) found.set(list[at], [list[at + 1], list[at + 2]]);
    return found;
  };
  const drain = () => {
    for (let entry; (entry = queue.shift()) !== undefined;) {
      const [path, a, b] = entry;
      const [classA, prototypeA, flagsA, functionA, listA] = left.objects[a];
      const [classB, prototypeB, flagsB, functionB, listB] = right.objects[b];
      if (classA !== classB) differ(path, 'class', classA, classB);
      if (flagsA !== flagsB) differ(path, 'flags', flagsA, flagsB);
      if (JSON.stringify(functionA) !== JSON.stringify(functionB)) differ(path, 'function', functionA, functionB);
      pair(`${path}.[[Prototype]]`, prototypeA, prototypeB);
      const ownA = properties(listA);
      const ownB = properties(listB);
      const only = (own, other) => [...own.keys()].filter((key) => !other.has(key));
      for (const key of only(ownA, ownB)) differ(step(path, key), 'only left', ownA.get(key), null);
      for (const key of only(ownB, ownA)) differ(step(path, key), 'only right', null, ownB.get(key));
      const orderA = [...ownA.keys()].filter((key) => ownB.has(key));
      const orderB = [...ownB.keys()].filter((key) => ownA.has(key));
      const moved = orderA.findIndex((key, at) => key !== orderB[at]);
      if (moved >= 0) differ(path, 'order', orderA[moved], orderB[moved]);
      for (const key of orderA) {
        const [attributesA, valueA] = ownA.get(key);
        const [attributesB, valueB] = ownB.get(key);
        if (attributesA !== attributesB) differ(step(path, key), 'attributes', attributesA, attributesB);
        compareValue(step(path, key), valueA, valueB);
      }
    }
  };
  for (const name of new Set([...Object.keys(left.roots), ...Object.keys(right.roots)])) {
    const path = name === 'global' ? 'global' : `(${name})`;
    if (!(name in left.roots) || !(name in right.roots)) {
      differ(path, 'root', name in left.roots, name in right.roots);
    } else {
      compareValue(path, left.roots[name], right.roots[name]);
    }
    drain();
  }
  return {
    differences,
    paired: rightOf.size,
    onlyLeft: left.objects.length - rightOf.size,
    onlyRight: right.objects.length - rightOf.size,
  };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const files = process.argv.slice(2);
  if (files.length !== 2) {
    console.error('Usage: node tools/global-shape/compare.mjs LEFT.json RIGHT.json');
    process.exit(2);
  }
  const result = compareShapes(...files.map((file) => JSON.parse(readFileSync(file, 'utf8'))));
  for (const { path, what, left, right } of result.differences) {
    console.log(`${path}: ${what}: ${JSON.stringify(left)} | ${JSON.stringify(right)}`);
  }
  console.log(`${result.paired} objects in both, ${result.onlyLeft} only left, ${result.onlyRight} only right, ` +
    `${result.differences.length} differences`);
  process.exitCode = result.differences.length === 0 ? 0 : 1;
}
