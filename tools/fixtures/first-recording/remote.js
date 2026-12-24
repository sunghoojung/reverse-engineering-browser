// Repository-owned test page code of tools/first-real-recording.py: calls through a
// port, with a proxy for what is on the other side.
const kept = new WeakMap(), SIDE = Symbol("side");
let asked = 0;
function ask(port, message, moved = []) {
  return new Promise((go, stop) => {
    const id = asked += 1;
    port.addEventListener("message", function hear({ data }) {
      if (!data || data.id !== id) return;
      port.removeEventListener("message", hear);
      if (data.error) stop(Object.assign(data.error.range ? new RangeError(data.error.text) : new Error(data.error.text)));
      else go(back(data.value));
    });
    port.start?.();
    port.postMessage({ id, ...message }, moved);
  });
}
const back = (value) => (value && value.port instanceof MessagePort ? wrap(value.port) : value);
const out = (value, moved) => {
  if (value && kept.has(value)) { const { port1, port2 } = new MessageChannel(); serve(value, port1); moved.push(port2); return { port: port2 }; }
  return value;
};
export const given = (value) => { kept.set(value, true); return value; };
export function wrap(port, path = []) {
  return new Proxy(function () {}, {
    get(_, name) {
      if (name === SIDE) return port;
      if (name === "then") { if (!path.length) return undefined; const value = ask(port, { kind: "get", path }); return value.then.bind(value); }
      return wrap(port, [...path, name]);
    },
    set(_, name, value) { ask(port, { kind: "set", path: [...path, name], value }); return true; },
    apply(_, __, list) { const moved = Array.isArray(list.at(-1)) && list.at(-1)[0] instanceof ArrayBuffer ? list.pop() : []; return ask(port, { kind: "call", path, list: list.map((one) => out(one, moved)) }, moved); },
    construct(_, list) { return ask(port, { kind: "new", path, list }); },
  });
}
export function serve(object, port) {
  port.addEventListener("message", async ({ data }) => {
    if (!data || !data.id) return;
    const { id, kind, path, list = [] } = data, moved = [];
    try {
      const holder = path.slice(0, -1).reduce((at, name) => at[name], object), last = path.at(-1), found = path.length ? holder[last] : object;
      let value;
      if (kind === "get") value = await found;
      else if (kind === "set") { holder[last] = data.value; value = true; }
      else if (kind === "new") value = given(Reflect.construct(found, list.map(back)));
      else value = await Reflect.apply(found, holder, list.map(back));
      port.postMessage({ id, value: out(value, moved) }, moved);
    } catch (error) { port.postMessage({ id, error: { text: error.message, range: error instanceof RangeError } }); }
  });
  port.start?.();
}
