// Repository-owned test page code of tools/first-real-recording.py, written by
// hand in the shape a bundler gives a page: a table of modules, exports behind
// getters, and parts that arrive as further scripts.
(() => {
  "use strict";
  const modules = {
    101: (module, exports, need) => {
      need.d(exports, { sum: () => sum, default: () => fallback });
      const fallback = "main";
      function sum(values) { return values.reduce((state, value) => step(state, value), seed); }
    },
    102: (module) => { module.exports = JSON.parse('{"name":"table","rows":[3,1,4,1,5,9,2,6]}'); },
    103: function (module, exports) {
      Object.defineProperty(exports, "__esModule", { value: true });
      exports.root = this === undefined ? 1 : 2;
      exports.global = (function () { try { return this || new Function("return this")(); } catch { return window; } })();
    },
    104: (module, exports, need) => {
      var table = need(102), helper = need.n(table);
      need.r(exports); need.d(exports, { start: () => start });
      async function start() {
        const [first, second] = await Promise.all([need.e(7).then(need.bind(need, 701)), need.e(8).then(need.t.bind(need, 801, 23))]);
        return need(101).sum([...helper().rows, first.default(4), second.twice(5), Object.keys(second).length]);
      }
    },
  };
  const loaded = {}, waiting = { 1: 0 };
  function need(id) {
    const known = loaded[id];
    if (known !== undefined) return known.exports;
    const module = (loaded[id] = { id, loaded: false, exports: {} });
    modules[id].call(module.exports, module, module.exports, need);
    module.loaded = true;
    return module.exports;
  }
  need.m = modules;
  need.o = (object, name) => Object.prototype.hasOwnProperty.call(object, name);
  need.d = (exports, getters) => {
    for (const name in getters) {
      if (need.o(getters, name) && !need.o(exports, name)) Object.defineProperty(exports, name, { enumerable: true, get: getters[name] });
    }
  };
  need.r = (exports) => {
    if (typeof Symbol !== "undefined" && Symbol.toStringTag) Object.defineProperty(exports, Symbol.toStringTag, { value: "Module" });
    Object.defineProperty(exports, "__esModule", { value: true });
  };
  need.n = (module) => {
    const getter = module && module.__esModule ? () => module.default : () => module;
    need.d(getter, { a: getter });
    return getter;
  };
  need.t = (value, mode) => {
    if (mode & 1) value = need(value);
    if (mode & 4 && typeof value === "object" && value && value.__esModule) return value;
    const space = Object.create(null); need.r(space);
    const names = {};
    for (let at = value; typeof at === "object" && at && at !== Object.prototype; at = Object.getPrototypeOf(at)) {
      Object.getOwnPropertyNames(at).forEach((name) => { names[name] = () => value[name]; });
    }
    names.default = () => value;
    need.d(space, names);
    return space;
  };
  const base = new URL(".", document.currentScript.src).href;
  need.l = (address, done) => {
    const script = document.createElement("script");
    script.charset = "utf-8"; script.timeout = 120; script.src = address;
    script.setAttribute("data-bundle", "parts");
    const timer = setTimeout(() => ended({ type: "timeout", target: script }), 120000);
    const ended = (event) => {
      script.onerror = script.onload = null; clearTimeout(timer);
      script.parentNode && script.parentNode.removeChild(script);
      done(event);
    };
    script.onerror = ended; script.onload = ended;
    document.head.appendChild(script);
  };
  need.e = (part) => {
    if (waiting[part] === 0) return Promise.resolve();
    if (waiting[part]) return waiting[part][2];
    const promise = new Promise((resolve, reject) => { waiting[part] = [resolve, reject]; });
    waiting[part][2] = promise;
    const failure = new Error();
    need.l(base + "bundler-part-" + part + ".js", (event) => {
      if (waiting[part] === 0) return;
      const type = event && (event.type === "load" ? "missing" : event.type), source = event && event.target && event.target.src;
      failure.message = "Loading part " + part + " failed.\n(" + type + ": " + source + ")";
      failure.name = "ChunkLoadError"; failure.type = type; failure.request = source;
      waiting[part][1](failure); waiting[part] = undefined;
    });
    return promise;
  };
  const arrived = (before, [parts, more]) => {
    for (const id in more) if (need.o(more, id)) need.m[id] = more[id];
    before && before([parts, more]);
    for (const part of parts) { waiting[part] && waiting[part][0](); waiting[part] = 0; }
  };
  const queue = (self.webpackParts = self.webpackParts || []);
  queue.forEach(arrived.bind(null, 0));
  queue.push = arrived.bind(null, queue.push.bind(queue));
  const environment = need(103);
  need(104).start().then(async (fixed) => {
    fixed = step(fixed, environment.root + (environment.global === window ? 1 : 2));
    // A part the server does not have: the page goes on without it.
    const lost = await need.e(9).catch((error) => error);
    fixed = step(fixed, lost.name.length + lost.type.length);
    answer(fixed, step(fixed, Math.floor(performance.now())));
  }, (error) => send({ error: String(error) }));
})();
