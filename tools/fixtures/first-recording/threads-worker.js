// Repository-owned test page code of tools/first-real-recording.py: a part of the work of threads.html.
let run, port;
const kinds = {
  async start({ module, port: given, from }) {
    const { exports } = await WebAssembly.instantiate(module);
    run = exports.sum; port = given;
    const heard = new Promise((go) => { port.onmessage = ({ data }) => go(data); });
    port.postMessage(run(from) + name.length);
    postMessage({ sum: run(from), heard: await heard });
  },
  part({ at }) { postMessage({ kind: "part", at, value: run(at * 10) }); },
  lend({ lent }) { for (let at = 0; at < lent.length; at += 1) lent[at] += at; postMessage({ lent }, [lent.buffer]); },
  async read({ source, target }) { await source.pipeThrough(new TransformStream({ transform(part, controller) { controller.enqueue(part.toUpperCase()); } })).pipeTo(target); },
  draw({ canvas }) { const pen = canvas.getContext("2d"); pen.fillStyle = "red"; pen.fillRect(0, 0, 32, 16); const picture = canvas.transferToImageBitmap(); postMessage({ picture }, [picture]); },
  nest({ module }) {
    const text = "onmessage = ({ data }) => { postMessage(new WebAssembly.Instance(data).exports.sum(20)); close(); }";
    const inner = new Worker(URL.createObjectURL(new Blob([text])));
    inner.onmessage = ({ data }) => postMessage(data);
    inner.postMessage(module);
  },
  throw() { throw new RangeError("a part that fails"); },
  end() { postMessage("ended"); close(); },
};
onmessage = ({ data }) => kinds[data.kind](data);
