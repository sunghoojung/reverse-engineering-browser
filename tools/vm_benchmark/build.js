// Turns the programs into pages with the pinned third-party tools. Runs only in
// `vm-benchmark.py build`, which gives it write access to the output and the
// tools' folder and nothing else. It requires the tools by absolute path; no
// interpreter is started inside their folder.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const crypto = require("node:crypto");
const zlib = require("node:zlib");

const plan = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const module_ = (name) => path.join(plan.deps, "node_modules", name);

// Both obfuscators draw random numbers. A seeded generator makes a build repeatable.
let state = 1;
const random = () => (state = (state * 48271) % 2147483647) / 2147483647;
Math.random = random;
crypto.randomInt = (low, high) => {
  if (high === undefined) [low, high] = [0, low];
  return low + Math.floor(random() * (high - low));
};

const write = (folder, name, text) => fs.writeFileSync(path.join(folder, name), text);
const esc = (text) => JSON.stringify(text).replace(/</g, "\\u003c");

// Every page computes once and posts what it got, as a page that sends a token does.
const page = (demo, scripts) => `<!doctype html>
<meta charset="utf-8">
<title>token</title>
${scripts}
<script>
window.send = (input, output) => fetch("/collect", {method: "POST",
  headers: {"content-type": "application/json"}, body: JSON.stringify({input, output: String(output)})});
window.demo = ${esc(demo)};
</script>
<script src="main.js"></script>
`;

async function virtualized(item, folder) {
  const {transpile} = require(module_("js-virtualizer/src/transpile.js"));
  const obfuscate = require(module_("js-virtualizer/src/postTranspilation/obfuscateCode.js"));
  const assembler = require(module_("js-virtualizer/src/utils/assembler.js"));
  // The tool's own chunks, so the instruction list is its own and not a guess.
  const toBytes = assembler.VMChunk.prototype.toBytes;
  let chunk = null;
  assembler.VMChunk.prototype.toBytes = function () {
    chunk = this.code;
    return toBytes.call(this);
  };
  state = item.seed;
  const source = "// @virtualize\n" + item.source;
  const result = await transpile(source, {fileName: "vm", writeOutput: false, passes: ["RemoveUnused"],
    vmOutputPath: path.join(folder, "vm.js"), transpiledOutputPath: path.join(folder, "program.js")});
  assembler.VMChunk.prototype.toBytes = toBytes;
  const names = result.vm.match(/const opNames = \[([\s\S]*?)\];/)[1].match(/[A-Z_0-9]+/g);

  // Compression is the one layer removed: a browser has no synchronous inflate.
  const program = result.transpiled
    .replace(/const JSVM = require\([^)]*\);/, "")
    .replace(/loadFromString\('([^']+)', 'base64'\)/, (_, packed) =>
      `loadFromString('${zlib.inflateSync(Buffer.from(packed, "base64")).toString("base64")}', 'base64')`);

  // Which instructions the demo input runs, seen on the readable machine.
  const module = {exports: {}};
  new Function("module", "require", result.vm)(module, () => zlib);
  const ran = new Set();
  class Traced extends module.exports {
    constructor() {
      super();
      for (const [number, run] of Object.entries(this.opcodes)) {
        this.opcodes[number] = (...args) => (ran.add(Number(number)), run(...args));
      }
    }
  }
  const navigator = {hardwareConcurrency: 8};
  new Function("JSVM", "navigator", `${program}; return p;`)(Traced, navigator)(item.demo);

  state = item.seed;
  const vm = item.hidden ? await obfuscate(result.vm) : result.vm;
  // Globals, because the obfuscated machine looks Node's names up on the global object.
  write(folder, "vm.js", `window.Buffer = {from: (text) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0))};
window.require = () => ({});
window.module = {exports: {}};
${vm}
window.JSVM = window.module.exports;
`);
  write(folder, "program.js", program);
  write(folder, "main.js", "send(demo, p(demo));\n");
  write(folder, "index.html", page(item.demo, '<script src="vm.js"></script>\n<script src="program.js"></script>'));

  let offset = 0;
  const instructions = chunk.map((op) => {
    const line = {offset, opcode: names.indexOf(op.name), name: op.name, operands: op.data.toString("hex")};
    offset += 1 + op.data.length;
    return line;
  });
  return {
    handlers: Object.fromEntries(names.map((name, number) => [number, name]).filter(([, name]) => name !== "NOP")),
    ran: [...ran].sort((a, b) => a - b),
    instructions,
    dispatcher: {file: "vm.js", what: "the JSVM run loop, which calls this.opcodes[byte]",
      located: item.hidden ? "not located inside the obfuscated text" : "run()"},
  };
}

async function lua(item, folder) {
  const {LuaFactory} = require(module_("wasmoon"));
  const engine = await new LuaFactory().createEngine();
  engine.global.set("SOURCE", item.source);
  // Stripped, so the page holds no names or line numbers of the program.
  const hex = await engine.doString(`local f = assert(load(SOURCE, "=p", "t"))
    return (string.dump(f, true):gsub(".", function(c) return string.format("%02x", c:byte()) end))`);
  engine.global.close();
  fs.copyFileSync(module_("wasmoon/dist/index.js"), path.join(folder, "wasmoon.js"));
  fs.copyFileSync(module_("wasmoon/dist/glue.wasm"), path.join(folder, "glue.wasm"));
  fs.copyFileSync(module_("wasmoon/LICENSE"), path.join(folder, "LICENSE.wasmoon"));
  write(folder, "program.js", `window.program = "${hex}";\n`);
  write(folder, "main.js", `(async () => {
  const engine = await new wasmoon.LuaFactory("glue.wasm").createEngine();
  engine.global.set("HEX", window.program);
  engine.global.set("INPUT", demo);
  const output = await engine.doString(\`local bytes = HEX:gsub("..", function(x)
    return string.char(tonumber(x, 16)) end)
    return assert(load(bytes, "=p", "b"))()\`);
  send(demo, output);
})();
`);
  write(folder, "index.html", page(item.demo, '<script src="wasmoon.js"></script>\n<script src="program.js"></script>'));
  return {chunk: hex};
}

function control(item, folder) {
  write(folder, "vm.wasm", Buffer.from(item.wasm, "base64"));
  write(folder, "program.js", `window.program = ${JSON.stringify(item.words)};\n`);
  // The machine's areas are those of tools/agent_swarm/owned_vm.py.
  write(folder, "main.js", `(async () => {
  let output = 0, view;
  const {instance} = await WebAssembly.instantiateStreaming(fetch("vm.wasm"),
    {page: {report: () => { output = view.getUint32(20, true); }}});
  view = new DataView(instance.exports.memory.buffer);
  view.setUint32(0, 4096, true);
  view.setUint32(4, 1024, true);
  view.setUint32(64, Number(demo), true);
  window.program.forEach((word, i) => view.setUint32(4096 + 4 * i, word, true));
  instance.exports.run();
  send(demo, output);
})();
`);
  write(folder, "index.html", page(item.demo, '<script src="program.js"></script>'));
  return {};
}

(async () => {
  const results = {};
  for (const item of plan.cases) {
    const folder = path.join(plan.out, item.id);
    fs.mkdirSync(folder, {recursive: true});
    const make = {jsv: virtualized, lua, control}[item.machine];
    results[item.id] = await make(item, folder);
  }
  fs.writeFileSync(path.join(plan.out, "build.json"), JSON.stringify(results));
  process.exit(0);
})().catch((error) => {
  console.error(error);
  process.exit(1);
});
