// Sends one dump to the server that served the page. Everything here is a
// constant and no function declaration, which would be a property of the global.
'use strict';
// collect.mjs --constants sets this: the dump is for a replay.
const forReplay = false;

// The getters walk.js calls when it is told none. tools/check-global-shape.mjs
// holds the two lists equal.
const GETTERS = [
  'document', 'navigator', 'location', 'history', 'screen', 'performance',
  'crypto', 'caches', 'indexedDB', 'customElements', 'visualViewport',
  'navigation', 'scheduler', 'trustedTypes', 'cookieStore', 'external',
  'styleMedia', 'speechSynthesis', 'menubar', 'fonts', 'launchQueue',
  'documentPictureInPicture', 'viewport', 'registration',
];

// Objects whose interfaces have no name on the global, so that no property leads
// to their prototypes and constants: `performance.memory`, the storage quotas of
// WebKit, what Brave puts on `navigator` and the WebGL extensions. Which
// extensions there are depends on the machine.
const objectsWithoutAName = function* () {
  yield ['performance.memory', () => performance.memory];
  yield ['navigator.webkitTemporaryStorage', () => navigator.webkitTemporaryStorage];
  yield ['navigator.brave', () => navigator.brave];
  for (const version of ['webgl', 'webgl2']) {
    let graphics = null;
    try {
      const canvas = typeof document === 'object' ? document.createElement('canvas') : new OffscreenCanvas(1, 1);
      graphics = canvas.getContext(version);
    } catch {
      // A machine or a global without WebGL.
    }
    for (const name of graphics?.getSupportedExtensions() ?? []) {
      yield [`${version}.${name}`, () => graphics.getExtension(name)];
    }
  }
};

// The names the walker is to read, in its order. It reads them from the global
// after it described that, so each of the others is a property of the global
// only while the walker reads it.
const getters = function* () {
  yield* GETTERS;
  for (const [name, get] of objectsWithoutAName()) {
    Object.defineProperty(globalThis, name, { get, configurable: true });
    yield name;
    delete globalThis[name];
  }
};

const globalShape = () =>
  describeGlobalShape(globalThis, forReplay ? { constants: true, getters: getters() } : {});

const reportGlobalShape = (name) => {
  const begin = performance.now();
  const dump = globalShape();
  const milliseconds = Math.round(performance.now() - begin);
  return fetch(`/dump/${name}?${milliseconds}`, { method: 'POST', body: JSON.stringify(dump) });
};
