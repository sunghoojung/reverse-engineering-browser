// Shared harness for tools/check-origin-trace-debugger.mjs. It owns the
// command line and repository root, the minimal DOM fixture, the fake interval
// clock, the Traffic request builder, app.js section extraction and the
// Sources Facts controller that several case modules share.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {readResearchUiApp} from '../research-ui-app.mjs';
import {countTextSource} from '../count-text-source.mjs';

const fieldsOnly = process.argv[2] === "--field-provenance-only";
if (process.argv[2] && process.argv[2].startsWith('--') && !fieldsOnly) {
  throw new Error('Rendered/CDP UI modes are retired; use --field-provenance-only for retained offline assertions. No rendered QA is claimed.');
}
const root = process.argv[fieldsOnly ? 3 : 2] || new URL("../..", import.meta.url).pathname;

// Other Sources checks share the Facts identity, reader and controller.
const sourceFactsUI = runInNewContext(
  countTextSource + (await readFile(join(root, 'apps/research-ui/source_facts.js'), 'utf8')) +
  ';({sourceFactsFields,sourceFactsIdentity,sourceFactsUnavailable,sourceFactsReadBytes,sourceLoneSurrogates,sourceLoneSurrogateNote,createSourceFactsController})',
  {TextEncoder, TextDecoder, Uint8Array, AbortController, setTimeout, clearTimeout, fetch, crypto},
);

// The elapsed-seconds counters of waits with no deadline run on a clock the
// test advances, so a slow runner cannot leave a counter behind a real sleep.
function fakeClock() {
  const timers = new Map();
  let now = 0, next = 1;
  return {
    globals: {Date: {now: () => now}, clearInterval: id => timers.delete(id),
      setInterval: (fn, ms) => { timers.set(next, {fn, ms, due: now + ms}); return next++; }},
    advance(ms) {
      now += ms;
      for (const [id, timer] of [...timers]) {
        while (timers.has(id) && timer.due <= now) { timer.due += timer.ms; timer.fn(); }
      }
    },
  };
}

// A minimal DOM verifies the real reconciliation code and bounded state, not
// pixels. `make rendered-ui-check` is the separate rendered interaction path.
class TrafficFixtureNode {
  constructor(tag = "div") {
    this.tagName = tag.toUpperCase(); this.children = []; this.dataset = {}; this.attributes = new Map(); this.style = {};
    this.listeners = new Map(); this.className = ""; this._text = ""; this.value = ""; this.scrollTop = 0; this.parentNode = null;
    this.classList = {add: name => {if (!this.className.split(" ").includes(name)) this.className += ` ${name}`;},
      remove: name => {this.className = this.className.split(" ").filter(value => value !== name).join(" ");},
      toggle: (name, active) => active ? this.classList.add(name) : this.classList.remove(name),
      contains: name => this.className.split(" ").includes(name)};
  }
  set textContent(value) {this._text = String(value); this.children.forEach(node => {node.parentNode = null;}); this.children = [];}
  get textContent() {return this._text + this.children.map(node => node.textContent).join("");}
  get lastElementChild() {return this.children.at(-1);}
  get offsetTop() {return Math.max(0, this.parentNode?.children.indexOf(this) ?? 0) * 28;}
  get offsetHeight() {return 28;}
  get isConnected() {return true;}
  setAttribute(key, value) {this.attributes.set(key, String(value));}
  getAttribute(key) {return this.attributes.get(key) ?? null;}
  removeAttribute(key) {this.attributes.delete(key);}
  addEventListener(key, callback) {this.listeners.set(key, [...(this.listeners.get(key) ?? []), callback]);}
  append(...nodes) {for (const node of nodes) this.insertBefore(node, null);}
  insertBefore(node, next) {node.remove(); node.parentNode = this; const index = next ? this.children.indexOf(next) : -1; this.children.splice(index < 0 ? this.children.length : index, 0, node);}
  replaceChildren(...nodes) {this._text = ""; this.children.forEach(node => {node.parentNode = null;}); this.children = []; this.append(...nodes);}
  remove() {if (this.parentNode) {if (this.contains(trafficDocument.activeElement)) trafficDocument.activeElement = null; const index = this.parentNode.children.indexOf(this); this.parentNode.children.splice(index, 1); this.parentNode = null;}}
  contains(node) {return node === this || this.children.some(child => child.contains(node));}
  matches(selector) {return selector[0] === "." ? this.classList.contains(selector.slice(1)) : selector === "[aria-pressed]" ? this.attributes.has("aria-pressed") : this.tagName.toLowerCase() === selector;}
  querySelectorAll(selector) {return this.children.flatMap(node => [...(node.matches(selector) ? [node] : []), ...node.querySelectorAll(selector)]);}
  querySelector(selector) {return this.querySelectorAll(selector)[0] ?? null;}
  focus() {trafficDocument.activeElement = this;}
  click() {for (const callback of this.listeners.get("click") ?? []) callback({target: this, currentTarget: this});}
}
const trafficDocument = {activeElement: null, createElement: tag => new TrafficFixtureNode(tag), createTextNode: text => {
  const node = new TrafficFixtureNode("text"); node.textContent = text; return node;
}};

// One Traffic row in the UI model; a patch overrides any field.
const uiRequest = (id, patch = {}) => ({id, path: `https://fixture.invalid/${id}`, method: "GET", status: "pending",
  time: "pending", type: "xhr", origin: "live", tabId: "fixture-tab", operation: "request_started", events: [], ...patch});

// Run the actual source load/refresh lifecycle with rendering and transport
// stubbed. This verifies retention and races, not browser interaction or pixels.
const appSource = await readResearchUiApp(root);
function appSection(start, end) {
  const offset = appSource.indexOf(start);
  const boundary = appSource.indexOf(end, offset);
  assert(offset >= 0 && boundary > offset, `Missing fixture boundary: ${start}`);
  return appSource.slice(offset, boundary);
}

export {appSection, appSource, fakeClock, root, sourceFactsUI, trafficDocument, TrafficFixtureNode, uiRequest};
