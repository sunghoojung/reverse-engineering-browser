// Native Console local completions and the WASM inspection identity and row
// window model. Exports the evidence model and WASM report later cases reuse.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {runInNewContext} from 'node:vm';
import {root} from './harness.mjs';
import {evidenceModelsSource} from '../evidence-models-source.mjs';

const sourceSyntax = (await Promise.all(["source_syntax.js", "source_syntax_mapping.js", "source_syntax_pretty.js", "source_syntax_tokens.js", "source_syntax_highlight.js"]
  .map(name => readFile(join(root, "apps/research-ui", name), "utf8")))).join("\n");

const complete = runInNewContext(
  sourceSyntax +
    (await readFile(join(root, "apps/research-ui/native_console_completion.js"), "utf8")) +
    ";nativeConsoleSuggestions",
);
const suggestions = text => complete(text, text.length)?.items.map(item => item.name) ?? [];
assert.deepEqual(Array.from(suggestions("document.que")), ["querySelector", "querySelectorAll"]);
for (const text of ["document.querySelector", "document.querySelectorAll", "window", "Math.log", "document.body"]) {
  assert.equal(complete(text, text.length), null, text);
  assert.equal(complete(text, text.length, true).items[0].name, text.split(".").at(-1), text);
}
const longerIdentifier = "document.querySelectorAll";
assert.ok(complete(longerIdentifier, "document.querySelector".length).items.some(item => item.name === "querySelector"));
assert.ok(suggestions('window.document.querySelector("main").classList.').includes("toggle"));
assert.ok(suggestions('document.querySelector(document.querySelector("a")).sty').includes("style"));
assert.ok(suggestions("window?.navigator.clipboard.re").includes("readText"));
assert.ok(suggestions("new Map().").includes("get"));
assert.ok(suggestions("[1, 2].ma").includes("map"));
assert.ok(suggestions('"snow 雪".toU').includes("toUpperCase"));
assert.ok(suggestions("Promise.resolve(1).th").includes("then"));
for (const text of ['"document.que', "'document.que", "`document.que", "// document.que", "/* document.que", "/document.que", "const pattern = /document.que", "customPageObject.", "window[pageGetter()]."]) {
  assert.equal(complete(text, text.length), null, text);
}
assert.ok(suggestions("/* inert */ document.que").includes("querySelector"));
assert.ok(suggestions("// inert\nMath.ra").includes("random"));
const middle = complete('"雪"; document.querySelectorAll("main")', 19);
assert.equal(middle.start, 14);
assert.equal(middle.end, 30);
assert.ok(middle.items.some(item => item.name === "querySelector"));
// Neither the source's length, a chain's length nor the number of matches
// limits a suggestion.
const afterLong = "a".repeat(1 << 20) + "; document.que";
assert.deepEqual(Array.from(suggestions(afterLong)), ["querySelector", "querySelectorAll"]);
assert.ok(suggestions("document.body" + ".parentElement".repeat(10000) + ".que").includes("querySelector"));
const everyGlobal = complete("", 0, true).items.map(item => item.name);
assert.ok(everyGlobal.length > 24 && new Set(everyGlobal).size === everyGlobal.length && everyGlobal.includes("window") && everyGlobal.includes("document"));
assert.equal(complete("document.", -1), null);
const completionQuery = runInNewContext(
  sourceSyntax +
  (await readFile(join(root, "apps/research-ui/native_console_completion.js"), "utf8")) +
  ";nativeConsoleCompletionQuery",
);
assert.deepEqual(Array.from(completionQuery("customPageObject.method", 23).path), ["customPageObject"]);
for (const text of ['"customPageObject.', "// obj.", "/* obj.", "/obj.", "const pattern = /obj.", "obj[pageGetter()].", "obj.method()."]) assert.equal(completionQuery(text, text.length), null, text);
assert.equal(completionQuery("a".repeat(1 << 20), 1 << 20).prefix.length, 1 << 20);
assert.equal(completionQuery("window.", -1), null);
assert.equal(completionQuery("a".repeat(129) + ".", 130).path[0].length, 129);
const deep = Array.from({length: 10000}, (_, index) => `p${index}`).join(".") + ".x";
assert.equal(completionQuery(deep, deep.length).path.length, 10000);
console.log("PASS local console completions of any source, chain or name length, lexical exclusions, property chains and UTF-16 replacement");
const ui = runInNewContext(
  evidenceModelsSource(root) +
    ";({isBrokerEvent,isWasmInspection})",
  { TextEncoder, URL },
);
// Reject foreign, malformed and misplaced binary listing windows before
// rendering them. A row's text has no length limit: names and branch tables are
// complete.
const wasmSource = {artifact_id: "1", sha256: "a".repeat(64), byte_size: 32};
const wasmRow = {kind: "instruction", byte_offset: 12, byte_end: 14, function_index: 0, text: "i32.const {value: 7}"};
const wasmReport = {schema: "wasm-inspection-v2", ...wasmSource, status: "decoded",
  sections: 1, defined_functions: 1, imported_functions: 0, instructions: 1,
  notice: "Static only", omissions: [], rows: [wasmRow], row_window: {offset: 0, rows: 1, total_rows: 1, next_offset: null}};
assert.equal(ui.isWasmInspection(wasmReport, wasmSource), true);
assert.equal(ui.isWasmInspection({...wasmReport, rows: [{...wasmRow, text: "x".repeat(65536)}]}, wasmSource), true);
assert.equal(ui.isWasmInspection({...wasmReport, rows: Array(2048).fill(wasmRow),
  row_window: {offset: 4096, rows: 2048, total_rows: 9000, next_offset: 6144}}, wasmSource), true);
for (const patch of [{sha256: "b".repeat(64)}, {artifact_id: "2"}, {byte_size: 33},
  {schema: "wasm-inspection-v1"}, {status: "confirmed"},
  {rows: Array(2049).fill(wasmRow), row_window: {offset: 0, rows: 2049, total_rows: 2049, next_offset: null}},
  {row_window: undefined}, {row_window: {offset: 0, rows: 2, total_rows: 2, next_offset: null}},
  {row_window: {offset: 1, rows: 1, total_rows: 1, next_offset: null}},
  {row_window: {offset: 0, rows: 1, total_rows: 3, next_offset: null}},
  {row_window: {offset: 0, rows: 1, total_rows: 1, next_offset: 1}},
  {rows: [wasmRow, {...wasmRow, byte_offset: 11}], row_window: {offset: 0, rows: 2, total_rows: 2, next_offset: null}},
  {rows: [{...wasmRow, byte_end: 33}]},
  {rows: [{...wasmRow, byte_offset: -1}]},
  {rows: [{...wasmReport.rows[0], text: "import e\nv"}]},
  {rows: [{...wasmReport.rows[0], text: "import e\rv"}]},
  {rows: [{...wasmReport.rows[0], text: "import e\u2028v"}]},
  {rows: [{...wasmReport.rows[0], text: "import e\u2029v"}]},
  {omissions: [null]}, {instructions: NaN}]) {
  assert.equal(ui.isWasmInspection({...wasmReport, ...patch}, wasmSource), false);
}
console.log("PASS WASM inspection identity, coordinates and row windows");

export {ui, wasmReport};
