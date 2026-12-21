// Describes the shape of a JavaScript global: every object reached from it
// through own properties and prototypes, and what each of their keys is.
// It must run before any other script, in the page, frame or worker described.
//
// It holds names, kinds and digests, never a page or machine value. It reads
// property descriptors, so it calls no getter, except the few named in GETTERS:
// each gives back one browser object, whose shape is described and not its data.
// docs/product/value-replay-v1.md says what the dump is for.
//
// One object is [class, prototype, flags, function, properties]:
//   prototype   the number of another object, or null
//   flags       1 callable, 2 constructor, 4 not extensible, 8 array
//   function    null, or [name, length, text]; text is 1 when toString() says
//               native code for that name, else a digest of the text
//   properties  key, attributes and value, one after the other. Attributes are
//               V8's: 1 read only, 2 not enumerable, 4 not configurable
// A key that is a symbol starts with "@"; a string key that starts with "@" has
// a second one. A value is the number of an object, or [kind, digest], or
// ["get", getter, setter] for an accessor.
'use strict';

// A constant and not a function declaration, so that it is not itself a property
// of the global.
const describeGlobalShape = (root, options = {}) => {
  const GETTERS = [
    'document', 'navigator', 'location', 'history', 'screen', 'performance',
    'crypto', 'caches', 'indexedDB', 'customElements', 'visualViewport',
    'navigation', 'scheduler', 'trustedTypes', 'cookieStore', 'external',
    'styleMedia', 'speechSynthesis', 'menubar', 'fonts', 'launchQueue',
    'documentPictureInPicture', 'viewport', 'registration',
  ];
  const objects = [];
  const numbers = new Map();
  const queue = [];
  const text = Function.prototype.toString;
  const tag = Object.prototype.toString;

  // 53 bits, for telling two values apart. It hides nothing from someone who
  // can guess the value.
  const digest = (string) => {
    let a = 0xdeadbeef;
    let b = 0x41c6ce57;
    for (let at = 0; at < string.length; ++at) {
      const unit = string.charCodeAt(at);
      a = Math.imul(a ^ unit, 2654435761);
      b = Math.imul(b ^ unit, 1597334677);
    }
    a = Math.imul(a ^ (a >>> 16), 2246822507) ^ Math.imul(b ^ (b >>> 13), 3266489909);
    b = Math.imul(b ^ (b >>> 16), 2246822507) ^ Math.imul(a ^ (a >>> 13), 3266489909);
    return (4294967296 * (2097151 & b) + (a >>> 0)).toString(36);
  };
  const isObject = (value) =>
    (typeof value === 'object' && value !== null) || typeof value === 'function';
  const keyText = (key) => typeof key === 'symbol' ? '@' + key.description
    : key[0] === '@' ? '@' + key : key;
  const number = (object) => {
    let known = numbers.get(object);
    if (known === undefined) {
      known = numbers.size;
      numbers.set(object, known);
      queue.push(object);
    }
    return known;
  };
  const isConstructor = (object) => {
    try {
      Reflect.construct(Object, [], object);
      return true;
    } catch {
      return false;
    }
  };
  // A name of the interface, not of the page: these are kept as they are.
  const isName = (key, owner) => key === Symbol.toStringTag ||
    (typeof owner === 'function' && key === 'name');
  const primitive = (value, key, owner, frozen) => {
    const kind = value === null ? 'null' : typeof value;
    if (kind === 'undefined' || kind === 'null') return [kind];
    if (kind === 'symbol') return [kind, value.description];
    if (kind === 'string' && isName(key, owner)) return [kind, digest(value), value];
    // A replay needs the interface constants themselves. A dump that is only
    // compared does not, so they are kept on request.
    if (options.constants && frozen && kind !== 'string') {
      return [kind, digest(String(value)), String(value)];
    }
    return [kind, digest(String(value))];
  };
  const describe = (object) => {
    const callable = typeof object === 'function';
    let about = null;
    let flags = 0;
    if (callable) {
      flags |= isConstructor(object) ? 3 : 1;
      const own = (key) => Object.getOwnPropertyDescriptor(object, key)?.value;
      const name = own('name');
      const length = own('length');
      const source = text.call(object);
      about = [
        typeof name === 'string' ? name : null,
        typeof length === 'number' ? length : null,
        source === `function ${name}() { [native code] }` ? 1 : digest(source),
      ];
    }
    if (!Object.isExtensible(object)) flags |= 4;
    if (Array.isArray(object)) flags |= 8;
    const properties = [];
    for (const key of Reflect.ownKeys(object)) {
      const found = Object.getOwnPropertyDescriptor(object, key);
      if (found === undefined) {
        properties.push(keyText(key), -1, ['gone']);
        continue;
      }
      const accessor = 'get' in found;
      const attributes = (accessor || found.writable ? 0 : 1) |
        (found.enumerable ? 0 : 2) | (found.configurable ? 0 : 4);
      let value;
      if (accessor) {
        value = ['get', found.get ? number(found.get) : null,
          found.set ? number(found.set) : null];
      } else if (isObject(found.value)) {
        value = number(found.value);
      } else {
        value = primitive(found.value, key, object, (attributes & 5) === 5);
      }
      properties.push(keyText(key), attributes, value);
    }
    const prototype = Object.getPrototypeOf(object);
    return [tag.call(object).slice(8, -1),
      prototype === null ? null : number(prototype), flags, about, properties];
  };
  const drain = () => {
    while (objects.length < queue.length) objects.push(describe(queue[objects.length]));
  };

  const roots = { global: number(root) };
  drain();
  // The global's own shape comes first, so these add to the end of the dump.
  for (const name of options.getters ?? GETTERS) {
    let holder = root;
    while (holder !== null && !Object.hasOwn(holder, name)) {
      holder = Object.getPrototypeOf(holder);
    }
    const getter = holder && Object.getOwnPropertyDescriptor(holder, name).get;
    if (!getter) continue;
    let value;
    try {
      value = getter.call(root);
    } catch (error) {
      roots[name] = String(error?.name);
      continue;
    }
    roots[name] = isObject(value) ? number(value) : typeof value;
    drain();
  }
  return {
    schema: 'reb-global-shape-v1',
    exposure: {
      global: tag.call(root).slice(8, -1),
      secure: root.isSecureContext === true,
      isolated: root.crossOriginIsolated === true,
    },
    roots,
    objects,
  };
};
