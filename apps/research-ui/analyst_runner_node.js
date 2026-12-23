#!/usr/bin/env node

"use strict";

const fs = require("node:fs");
const vm = require("node:vm");

let correlation = {run_id: 0, script_id: 0, library_generation: 0};
let answered = false;

const write = value => {
  answered = true;
  process.stdout.write(JSON.stringify(value));
};

const writeFailure = message => write({
  protocol_version: 1,
  ...correlation,
  ok: false,
  outcome: "failed",
  result_type: "error",
  result_text: "",
  result_truncated: false,
  logs: [],
  logs_truncated: false,
  duration_ms: 0,
  error: String(message).slice(0, 512)
});

// The script's realm has no timers or I/O, so once this process has nothing
// left to do, a promise the script still awaits can never settle.
process.once("beforeExit", () => {
  if (!answered) writeFailure("The analyst script awaited a promise that nothing can settle");
});

const readHeader = (line, context) => {
  const header = JSON.parse(line);
  if (!header || typeof header !== "object" || Array.isArray(header) || header.protocol_version !== 3 ||
      typeof header.source !== "string") {
    throw new Error("Analyst runner input is malformed");
  }
  correlation = {
    run_id: Number.isSafeInteger(header.run_id) ? header.run_id : 0,
    script_id: Number.isSafeInteger(header.script_id) ? header.script_id : 0,
    library_generation: Number.isSafeInteger(header.library_generation) ? header.library_generation : 0
  };
  const {source, ...input} = header;
  context.REBAddInput(JSON.stringify(input));
  return header;
};

// Only primitives, and a byte array made in the script's realm, cross into
// it, so nothing the script can reach leads back to this realm.
const main = async () => {
  const corePath = process.argv[2];
  if (!corePath) throw new Error("Analyst runner core path is required");
  // Runner input v3: JSON lines (the run, then records of its evidence lists),
  // an empty line, then the selected artifact's bytes. Each line enters the
  // script's realm as it arrives, so no string holds the whole evidence.
  const context = vm.createContext(Object.create(null), {
    name: "reb-local-analyst",
    codeGeneration: {strings: false, wasm: false}
  });
  vm.runInContext(fs.readFileSync(corePath, "utf8"), context, {filename: "reb-local-analyst-core.js"});
  let header = null;
  let pending = [];
  let artifact = null;
  for await (const chunk of process.stdin) {
    let start = 0;
    while (artifact === null) {
      const end = chunk.indexOf(10, start);
      if (end < 0) break;
      pending.push(chunk.subarray(start, end));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = end + 1;
      if (header === null) header = readHeader(line, context);
      else if (line === "") artifact = [];
      else context.REBAddInput(line);
    }
    (artifact ?? pending).push(chunk.subarray(start));
  }
  if (artifact === null) throw new Error("Analyst runner input ended before its evidence did");
  const bytes = Buffer.concat(artifact);
  artifact.length = 0;
  const selected = header.evidence && header.evidence.selected_artifact;
  if (selected ? bytes.length !== selected.byte_size : bytes.length !== 0) {
    throw new Error("Analyst runner input does not match the selected artifact's byte size");
  }
  const program = `REBExecuteAnalyst(...REBTakeInput(), async function(WB, Utils, console) {\n"use strict";\n${header.source}\n});\n//# sourceURL=reb-local-analyst.js`;
  if (selected) {
    let text = null;
    try { text = new TextDecoder("utf-8", {fatal: true}).decode(bytes); } catch { text = null; }
    context.REBSelectedText = text;
    const inner = vm.runInContext(`new Uint8Array(${bytes.length})`, context);
    inner.set(bytes);
    context.REBSelectedBytes = inner;
  }
  const script = new vm.Script(program, {filename: "reb-local-analyst.js"});
  write(await script.runInContext(context, {breakOnSigint: true}));
};

main().catch(error => {
  writeFailure(error && error.message ? error.message : error);
  process.exitCode = 1;
});
