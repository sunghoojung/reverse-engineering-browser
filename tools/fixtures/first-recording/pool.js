// Repository-owned test page code of tools/first-real-recording.py: the worker of pool.html.
import { add } from "./module-b.js";
let joined = null;
const own = {
  about: { name: self.name, deep: { list: [1, new Map([[1, 2]]), 3] } },
  add: (a, b) => add(a, b),
  slow: (n) => new Promise((go) => setTimeout(() => go(n * n), 6 - n)),
  fails(value) { return value.no.such; },
  fill(buffer) { new Uint8Array(buffer).fill(9); return buffer; },
  join(port) { joined = port; port.onmessage = ({ data, ports }) => { if (ports[0]) ports[0].postMessage(data * 2); }; },
  over(value) { const { port1, port2 } = new MessageChannel(); return new Promise((go) => { port1.onmessage = ({ data }) => go(data); joined.postMessage(value, [port2]); }); },
  async paint(canvas) { const brush = canvas.getContext("2d"); brush.fillStyle = "#010203"; brush.fillRect(0, 0, 9, 9); await new Promise((go) => requestAnimationFrame(go)); return [...brush.getImageData(8, 8, 2, 1).data].filter((one) => one > 9).length; },
  nested(n) { const text = "onmessage = ({ data }) => { postMessage(data + 1); close(); }"; return new Promise((go) => { const inner = new Worker(URL.createObjectURL(new Blob([text]))); inner.onmessage = ({ data }) => go(data); inner.postMessage(n); }); },
  async asks(address) { const { values } = await (await fetch(new URL(address, location.href))).json(); return values; },
  says(name, value) { const line = new BroadcastChannel(name); line.postMessage(value); line.close(); },
};
addEventListener("message", async ({ data: { id, path, given } }) => {
  try {
    const holder = path.slice(0, -1).reduce((all, name) => all[name], own), found = holder[path.at(-1)], value = given ? await Reflect.apply(found, holder, given) : found;
    postMessage({ id, value }, value instanceof ArrayBuffer ? [value] : []);
  } catch (error) { postMessage({ id, error: { message: error.message, name: error.name } }); }
});
