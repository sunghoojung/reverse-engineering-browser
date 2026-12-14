#!/usr/bin/env node
// Execute every shipped script in HTML order against a DOM model. This is NOT
// browser rendering, focus, layout, live capture or Brave-build acceptance.
// Install the explicit dev-only lockfile with:
// npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const {setImmediate: nextTurn} = require('node:timers/promises');
const {parseHTML} = require('./ui-startup-deps/node_modules/linkedom');
const root = path.resolve(__dirname, '..');
const ui = path.join(root, 'apps/research-ui');

// What `load` registers while it runs: event listeners on a node, the window or
// a media query (on- properties included), timers and observers.
function registeredDuring(window, load) {
  const found = [], undo = [];
  const note = (owner, name, label) => {
    const original = owner?.[name];
    if (typeof original !== 'function') return;
    owner[name] = function (...args) {
      found.push(label(args));
      return original.apply(this, args);
    };
    undo.push(() => { owner[name] = original; });
  };
  const listener = ([type]) => `addEventListener('${type}')`;
  // The window's method is bound to the node method, so it is taken first.
  note(window, 'addEventListener', listener);
  let nodes = window.document;
  while (!Object.hasOwn(nodes, 'addEventListener')) nodes = Object.getPrototypeOf(nodes);
  note(nodes, 'addEventListener', listener);
  for (const name of ['setTimeout', 'setInterval', 'setImmediate', 'requestAnimationFrame', 'requestIdleCallback', 'queueMicrotask']) {
    note(window, name, () => `${name}()`);
  }
  for (const name of ['MutationObserver', 'ResizeObserver', 'IntersectionObserver', 'PerformanceObserver']) {
    note(window[name]?.prototype, 'observe', () => `${name}.observe()`);
  }
  const {matchMedia} = window;
  window.matchMedia = query => {
    const heard = () => { found.push(`matchMedia('${query}') listener`); };
    return {...matchMedia(query), addEventListener: heard, addListener: heard};
  };
  undo.push(() => { window.matchMedia = matchMedia; });
  // Only elements route on- properties through addEventListener.
  const handlers = () => [['window', window], ['document', window.document]].flatMap(([owner, target]) =>
    Object.keys(target).filter(name => name.startsWith('on') && typeof target[name] === 'function')
      .map(name => [`${owner}.${name}`, target[name]]));
  const before = new Map(handlers());
  try {
    load();
  } finally {
    undo.reverse().forEach(restore => restore());
  }
  return [...found, ...handlers().filter(([name, value]) => before.get(name) !== value).map(([name]) => `${name} =`)];
}

// Shared with check-native-only-ui.mjs: one offline loader for every shipped
// script, so both checks exercise the same production controllers. The scripts
// named in `declarationOnly` are watched, and what they register while loading
// is returned in `registered`.
function loadShippedUi({declarationOnly = []} = {}) {
  const {window: linked} = parseHTML(fs.readFileSync(path.join(ui, 'index.html'), 'utf8'));
  // LinkeDOM's window answers every read of navigator with a new object, so a
  // clipboard set on one was lost. The page's window keeps one navigator.
  const navigator = {userAgent: linked.navigator.userAgent, clipboard: {writeText: async () => {}}};
  const window = new Proxy(linked, {
    get: (target, name) => name === 'navigator' ? navigator : name === 'window' ? window : Reflect.get(target, name)
  });
  const storage = new Map(), forbidden = [], asyncErrors = [];
  const onRejection = error => asyncErrors.push(error);
  process.on('unhandledRejection', onRejection);
  Object.assign(window, {
    location: {protocol: 'file:', href: 'file:///index.html', search: '', hash: '', origin: 'null'},
    URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, Blob, Headers, Request, Response,
    atob, btoa, performance, console,
    // An exception the page reports and carries on from, as WebKit's reportError does.
    reportError: error => asyncErrors.push(error),
    localStorage: {
      getItem: key => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, String(value)),
      removeItem: key => storage.delete(key)
    },
    matchMedia: () => ({matches: false, addEventListener() {}, removeEventListener() {}}),
    getComputedStyle: () => ({getPropertyValue: () => '', display: 'block'}),
    // Deliberately no rendering/focus/timer simulation. Synchronous controller
    // execution and asynchronous rejection handling are the tested boundary.
    requestAnimationFrame: () => 0, cancelAnimationFrame() {},
    setTimeout: () => 0, clearTimeout() {}, setInterval: () => 0, clearInterval() {},
    ResizeObserver: class {observe() {} disconnect() {}},
    IntersectionObserver: class {observe() {} disconnect() {}},
    WebSocket: class {
      constructor() {forbidden.push('WebSocket'); throw Error('WebSocket forbidden in native-only viewer');}
    },
    fetch: async input => {
      const url = new URL(typeof input === 'string' ? input : input.url, 'https://fixture.invalid');
      if (url.pathname.startsWith('/api/debugger')) forbidden.push(url.pathname);
      throw Error('Offline DOM-model fixture: network is unavailable');
    },
    CSS: {escape: text => text}, devicePixelRatio: 1, innerWidth: 1440, innerHeight: 900
  });
  window.HTMLElement.prototype.getBoundingClientRect = function () {
    return {x: 0, y: 0, width: 100, height: 30, top: 0, left: 0, right: 100, bottom: 30};
  };
  window.HTMLElement.prototype.scrollIntoView = function () {};
  window.HTMLElement.prototype.showModal = function () {this.open = true;};
  window.HTMLElement.prototype.close = function () {this.open = false;};
  // LinkeDOM omits the browser's first-option default selection behavior.
  Object.defineProperty(window.HTMLSelectElement.prototype, 'value', {
    configurable: true,
    get() {return this._testValue ?? this.querySelector('option[selected]')?.value ?? this.querySelector('option')?.value ?? '';},
    set(value) {this._testValue = String(value);}
  });
  const context = vm.createContext(window);
  context.window = window;
  context.globalThis = window;
  const scripts = [...window.document.querySelectorAll('script[src]')];
  assert(scripts.length > 0, 'the real entrypoint must declare scripts');
  const registered = [], watched = new Set();
  for (const script of scripts) {
    const relative = script.getAttribute('src');
    const filename = path.resolve(ui, relative);
    assert(filename.startsWith(ui + path.sep), 'only shipped local scripts may execute');
    const run = () => vm.runInContext(fs.readFileSync(filename, 'utf8'), context, {filename: relative, timeout: 10000});
    if (!declarationOnly.includes(relative)) run();
    else {
      watched.add(relative);
      registered.push(...registeredDuring(window, run).map(what => `${relative}: ${what}`));
    }
  }
  assert.equal(watched.size, declarationOnly.length, 'every declaration-only script must be one the entrypoint loads');
  const release = () => process.removeListener('unhandledRejection', onRejection);
  return {window, context, scripts, forbidden, asyncErrors, registered, release};
}

async function main() {
  // app.js is the one application script that runs anything while it loads.
  const {researchUiAppFiles} = await import('./research-ui-app.mjs');
  const parts = researchUiAppFiles.filter(name => name !== 'app.js');
  const {context, scripts, forbidden, asyncErrors, registered, release} = loadShippedUi({declarationOnly: parts});
  assert.deepEqual(registered, [], 'application script parts must only declare while they load');
  // These are the actual production controllers, not copied definitions.
  vm.runInContext(`
    showScreen('sources'); showScreen('traffic'); showScreen('api-collection');
    showScreen('vm'); showScreen('tools');
    // Field trace and Compare were fed only by CDP request bodies.
    for (const name of ['openFieldProvenance', 'renderTrafficComparison', 'trafficExchange']) {
      if (typeof globalThis[name] !== 'undefined') throw new Error(name + ' must not ship');
    }
  `, context, {timeout: 10000});
  // Positive live capture is tested by the separate C++→Rust→viewer golden gate.
  // This authored row only tests startup's real native panel and truthful labels.
  const fixture = process.env.REB_NATIVE_WASM_WORKSPACE_INPUT
    ? JSON.parse(fs.readFileSync(process.env.REB_NATIVE_WASM_WORKSPACE_INPUT, 'utf8')).workspaces[0]
    : {native_wasm_observation_count: 1, native_wasm_observations: [{
      event: {session_id: '1', process_id: 1, sequence_number: '1'},
      function_index: 0, module_byte_offset: 47, selector: 0xffffffff,
      table_count: 2, sample_index: 0, selected_arm: 2, is_default: true
    }]};
  context.nativeStartupFixture = fixture;
  const text = vm.runInContext('renderNativeWasmObservations(nativeStartupFixture).textContent', context);
  assert(text.includes('guest PC unknown'));
  assert(text.includes('4294967295'));
  assert(text.includes('default arm'));
  assert(text.includes('a host, other-instance, or non-Liftoff caller is unknown'));
  assert(text.includes('The parent event id stays unset'));
  context.nativeGuestStartupFixture = {native_guest_sample_count: 2, native_guest_samples: [{
    event: {session_id: '101', process_id: 3, sequence_number: '105'},
    instruction_pointer: 7, opcode: 42, instance_id: '18446744073709551615', interpretation: 'explicit-adapter'
  }]};
  const guestText = vm.runInContext('renderNativeWasmObservations(nativeGuestStartupFixture).textContent', context);
  assert(guestText.includes('Native guest state (adapter interpreted)'));
  assert(guestText.includes('PC 7 bytes'));
  assert(guestText.includes('18446744073709551615'));
  assert(guestText.includes('explicit-adapter'));
  assert(guestText.includes('session 101 · process 3 · seq 105 · native probe · vm/wasm_guest_dispatch'));
  assert(guestText.includes('1 accepted guest samples are outside the retained window.'));
  await nextTurn();
  await nextTurn();
  assert.deepEqual(forbidden, [], 'startup/navigation must not attempt CDP transport');
  assert.deepEqual(asyncErrors, [], 'all asynchronous startup failures must be handled');
  release();
  console.log(`PASS ${parts.length} application script parts register no listener, timer or observer while loading`);
  console.log(`PASS ${scripts.length} actual shipped scripts, retained navigation and native observation panel (offline DOM model; no browser rendering/focus or live capture claimed)`);
}
module.exports = {loadShippedUi};
if (require.main === module) main().catch(error => {console.error(error); process.exitCode = 1;});
