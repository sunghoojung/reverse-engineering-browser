// Repository-owned test worker of tools/first-real-recording.py: what code that
// looks at the machine does in a worker, where a page cannot watch it.
importScripts("worker-part.js");
self.onmessage = async ({ data: seed }) => {
  const step = (state, value) => value & 1 ? (state * 31 + value) % 1000003 : (state ^ (value * 7)) % 1000003;
  let fixed = seed, mixed = seed;
  for (const name of ["userAgent", "language", "platform", "hardwareConcurrency"]) mixed = step(mixed, String(navigator[name]).length);
  fixed = step(fixed, self.constructor.name.length + location.pathname.length);
  fixed = step(fixed, self instanceof DedicatedWorkerGlobalScope ? 1 : 2);
  fixed = step(fixed, typeof window === "undefined" && typeof document === "undefined" ? 3 : 4);
  for (const value of crypto.getRandomValues(new Uint8Array(8))) mixed = step(mixed, value);
  mixed = step(mixed, Math.floor(performance.now()));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const values = (await (await fetch("data.json?seed=" + seed)).json()).values;
  for (const value of values) fixed = step(fixed, part(value));
  const canvas = new OffscreenCanvas(32, 16);
  const context = canvas.getContext("2d");
  context.fillText("seed", 1, 10);
  fixed = step(fixed, canvas.width + (await canvas.convertToBlob()).type.length);
  const gl = new OffscreenCanvas(1, 1).getContext("webgl");
  const debug = gl?.getExtension("WEBGL_debug_renderer_info");
  if (debug) mixed = step(mixed, gl.getParameter(debug.UNMASKED_RENDERER_WEBGL).length);
  const channel = new MessageChannel();
  await new Promise((resolve) => { channel.port1.onmessage = resolve; channel.port2.postMessage(1); });
  postMessage({ fixed, mixed });
};
