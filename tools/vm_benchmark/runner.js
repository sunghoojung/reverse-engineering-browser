// Runs one function on a list of inputs. The code may come from a solver model, so
// score.py starts this with Node's permission model and an empty environment.
"use strict";
const vm = require("node:vm");

// What a page and Node both have beside the language, of that what gives its result at once. SOLVER.md lists it.
const SHARED = {TextDecoder, TextEncoder, URL, URLSearchParams, atob, btoa, structuredClone};

let text = "";
process.stdin.on("data", (chunk) => (text += chunk));
process.stdin.on("end", () => {
  const {code, name, inputs} = JSON.parse(text);
  // No eval, Function or Wasm from bytes, so an answer cannot unpack code it carries as data.
  const context = vm.createContext({...SHARED}, {codeGeneration: {strings: false, wasm: false}});
  let broken = false;
  try {
    vm.runInContext(code, context, {timeout: 1000});
  } catch {
    broken = true;
  }
  const outputs = inputs.map(([input, env]) => {
    if (broken) return {error: true};
    context.__input = input;
    context.__env = JSON.stringify(env);
    try {
      const out = vm.runInContext(
        `var env = JSON.parse(__env); var navigator = env.navigator;
         (() => { const out = ${name}(__input, env); return out === undefined || out === null ? null : String(out); })()`,
        context, {timeout: 1000});
      return {output: out};
    } catch {
      return {error: true};
    }
  });
  process.stdout.write(JSON.stringify(outputs));
});
