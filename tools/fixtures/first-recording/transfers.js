// Repository-owned test worker of tools/first-real-recording.py: a module that
// paints on a canvas of the page and answers on a port that came with it.
import { add } from "./module-b.js";
self.addEventListener("message", ({ data }) => {
  if (data.call) { const channel = new BroadcastChannel(data.call); channel.postMessage("called"); channel.close(); return; }
  const { canvas, bitmap, port, bytes } = data;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  context.fillStyle = "white"; context.fillRect(0, 0, canvas.width, canvas.height);
  context.drawImage(bitmap, 0, 0); bitmap.close();
  let dark = 0; const { data: shades } = context.getImageData(0, 0, 8, 8);
  for (let i = 0; i < shades.length; i += 4) if (shades[i] < 128) dark += 1;
  let sum = 0; for (const byte of bytes) sum = add(sum, byte);
  port.onmessage = ({ data: { i, when, list, error } }) => {
    port.postMessage({ i, text: when.toISOString() + error.name + error.message, again: list });
  };
  requestAnimationFrame(() => self.postMessage({ about: "painted", width: canvas.width, dark, sum, name: self.name }));
});
