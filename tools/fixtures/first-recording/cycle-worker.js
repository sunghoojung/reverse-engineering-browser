import { name, other, count } from "./cycle-a.js";
onmessage = async ({ data }) => {
  const late = await import(`./cycle-${data}.js`);
  postMessage([late.value, late.default.made, self.name]);
  try { importScripts("answer.js"); } catch (error) { postMessage([error.name, error instanceof TypeError]); }
};
// What comes while the modules wait would find nobody here, so the page is told.
postMessage([name.length, other().length, count.times]);
