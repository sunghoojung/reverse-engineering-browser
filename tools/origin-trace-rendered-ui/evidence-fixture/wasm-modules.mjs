// Wasm modules the rendered UI fixture builds by hand, so it needs no wat
// tool: the Sources Map module, the offline runner, the flattened dispatcher,
// the block graph shapes, named functions and the Readable view loop.
import assert from 'node:assert/strict';

// A deterministic module for the Sources Map: structure, a repetitive data
// segment and a noisy one, so entropy and kind both have regions to show. About
// 1 MiB by default. REB_RENDERED_UI_MAP_MIB raises it for a memory measurement;
// the bytes are generated at test time and never committed.
function mapFixtureModule() {
  const mebibytes = Number(process.env.REB_RENDERED_UI_MAP_MIB ?? 1);
  assert(Number.isSafeInteger(mebibytes) && mebibytes >= 1 && mebibytes <= 512, 'REB_RENDERED_UI_MAP_MIB must be 1 to 512');
  const segmentBytes = mebibytes * 420 * 1024;
  const leb = value => { const out = []; do { let byte = value & 0x7f; value >>>= 7; if (value) byte |= 0x80; out.push(byte); } while (value); return out; };
  const section = (id, body) => Buffer.concat([Buffer.from([id, ...leb(body.length)]), body]);
  let state = 0x2545f491;
  const noise = Buffer.alloc(segmentBytes);
  const pattern = Buffer.alloc(segmentBytes);
  for (let index = 0; index < segmentBytes; index += 1) {
    state ^= state << 13; state ^= state >>> 17; state ^= state << 5; state >>>= 0;
    noise[index] = state & 0xff;
    pattern[index] = (index >> 12) & 0x0f;
  }
  const segment = bytes => Buffer.concat([Buffer.from([0, 0x41, 0, 0x0b, ...leb(bytes.length)]), bytes]);
  const body = Buffer.concat([Buffer.from([0]), Buffer.alloc(180 * 1024, 0x01), Buffer.from([0x0b])]);
  const code = Buffer.concat([Buffer.from([1, ...leb(body.length)]), body]);
  return Buffer.concat([Buffer.from('\0asm\x01\0\0\0', 'latin1'),
    section(1, Buffer.from([1, 0x60, 0, 0])), section(3, Buffer.from([1, 0])), section(10, code),
    section(11, Buffer.concat([Buffer.from([2]), segment(pattern), segment(noise)]))]);
}

// Run offline (test42): add(a, b) returns a + b, and stamp(a, b) adds a clock
// read from the import env.now, so it traps until that import is stubbed. One
// page of memory takes the dialog's writes and reads. The export names are
// markup, which must stay text. Built by hand like the module
// below; tools/fixtures/wasm-runs/ holds the .wat fixtures the Rust tests use.
export const RUN_OFFLINE_ARTIFACT_ID = '450';
function offlineRunnerWasm() {
  const text = value => [...Buffer.from(value, 'utf8')];
  const name = value => [text(value).length, ...text(value)];
  const section = (id, data) => [id, data.length, ...data];
  const add = [0x00, 0x20, 0, 0x20, 1, 0x6a, 0x0b];
  const stamp = [0x00, 0x20, 0, 0x10, 0, 0xaa, 0x6a, 0x0b];
  return Buffer.from([0x00, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
    ...section(1, [2, 0x60, 2, 0x7f, 0x7f, 1, 0x7f, 0x60, 0, 1, 0x7c]),
    ...section(2, [1, ...name('env'), ...name('now'), 0x00, 1]),
    ...section(3, [2, 0, 0]),
    ...section(5, [1, 0x00, 1]),
    ...section(7, [2, ...name('add'), 0x00, 1, ...name('stamp<b>'), 0x00, 2]),
    ...section(10, [2, add.length, ...add, stamp.length, ...stamp])]);
}

// A flattened dispatcher: a loop around a br_table with one block per arm, each
// arm branching back to the loop. Built here so the fixture needs no wat tool.
function dispatcherWasm(arms) {
  const leb = n => { const out = []; do { let b = n & 127; n >>>= 7; out.push(n ? b | 128 : b); } while (n); return out; };
  const section = (id, data) => [id, ...leb(data.length), ...data];
  const body = [1, 1, 0x7f, 0x03, 0x40, 0x02, 0x40];
  for (let index = 0; index < arms; index += 1) body.push(0x02, 0x40);
  body.push(0x20, 0, 0x0e, ...leb(arms));
  for (let index = 0; index < arms; index += 1) body.push(...leb(index));
  body.push(...leb(arms));
  for (let index = 0; index < arms; index += 1) body.push(0x0b, 0x41, ...leb(index & 63), 0x21, 0, 0x0c, ...leb(arms - index));
  body.push(0x0b, 0x41, 0, 0x0f, 0x0b, 0x41, 1, 0x0b);
  return Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...section(1, [1, 0x60, 1, 0x7f, 1, 0x7f]), ...section(3, [1, 0]),
    ...section(7, [1, 8, ...Buffer.from('dispatch'), 0, 0]), ...section(10, [1, ...leb(body.length), ...body])]);
}

// test25b: one function per shape the block graph must draw well, as compilers
// emit them: a sparse switch ladder (a br_if chain into nested case blocks, as
// LLVM lowers one), an interpreter loop around a 256-arm br_table, and nested
// loops with a diamond in each. `emit` writes the body; locals 0 to 2 are i32.
function shapedWasm(name, emit) {
  const leb = n => { const out = []; do { let b = n & 127; n >>>= 7; out.push(n ? b | 128 : b); } while (n); return out; };
  const sleb = n => { const out = []; for (;;) { const b = n & 127; n >>= 7; if ((n === 0 && !(b & 64)) || (n === -1 && b & 64)) { out.push(b); return out; } out.push(b | 128); } };
  const section = (id, data) => [id, ...leb(data.length), ...data];
  const body = [];
  const op = (...bytes) => { for (const byte of bytes) body.push(byte); };
  const shape = {op, leb, constant: value => op(0x41, ...sleb(value)),
    work: count => { for (let i = 0; i < count; i += 1) { op(0x20, 1); shape.constant(i + 3); op(0x6a, 0x21, 1); } },
    test: mask => { op(0x20, 0); shape.constant(mask); op(0x71); }};
  emit(shape);
  op(0x20, 1);
  const code = [1, 3, 0x7f, ...body, 0x0b];
  return Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...section(1, [1, 0x60, 1, 0x7f, 1, 0x7f]), ...section(3, [1, 0]),
    ...section(7, [1, name.length, ...Buffer.from(name), 0, 0]), ...section(10, [1, ...leb(code.length), ...code])]);
}
const ladderWasm = cases => shapedWasm('ladder', ({op, leb, constant, work}) => {
  op(0x02, 0x40);
  for (let i = 0; i < cases; i += 1) op(0x02, 0x40);
  for (let i = 0; i < cases; i += 1) { op(0x20, 0); constant(i * 7 + 3); op(0x46, 0x0d, ...leb(i)); }
  op(0x0c, ...leb(cases));
  for (let i = 0; i < cases; i += 1) { op(0x0b); work(2); op(0x0c, ...leb(cases - 1 - i)); }
  op(0x0b);
});
const dispatchLoopWasm = (arms, armWork) => shapedWasm('dispatch', ({op, leb, constant, work, test}) => {
  op(0x03, 0x40, 0x02, 0x40);
  for (let i = 0; i < arms; i += 1) op(0x02, 0x40);
  op(0x20, 0, 0x20, 1, 0x6a); constant(255); op(0x71, 0x0e, ...leb(arms));
  for (let i = 0; i < arms; i += 1) op(...leb(i));
  op(...leb(arms));
  for (let i = 0; i < arms; i += 1) {
    op(0x0b);
    for (let w = 0; w < armWork; w += 1) { test(1 << (w % 8)); op(0x04, 0x40); work(1); op(0x05); work(1); op(0x0b); }
    op(0x20, 1); constant(1); op(0x6a, 0x21, 1, 0x0c, ...leb(arms - i));
  }
  op(0x0b, 0x20, 1, 0x0f, 0x0b);
});
const loopNestWasm = (depth, repeat) => shapedWasm('loops', ({op, constant, work, test}) => {
  for (let r = 0; r < repeat; r += 1) {
    for (let d = 0; d < depth; d += 1) { op(0x02, 0x40, 0x03, 0x40); test(1 << (d % 8)); op(0x04, 0x40); work(1); op(0x05); work(1); op(0x0b); }
    for (let d = 0; d < depth; d += 1) { op(0x20, 2); constant(1); op(0x6a, 0x22, 2); constant(d + 10); op(0x49, 0x0d, 0); test(2); op(0x0d, 1, 0x0b, 0x0b); }
  }
});

// test39: an import (func 0), an unexported helper (func 1) and an export
// (func 2) that calls it, so a name shows on a header and on a call row.
export const NAMED_WASM_ARTIFACT_ID = '420';
function namedFunctionsWasm() {
  const leb = n => { const out = []; do { let b = n & 127; n >>>= 7; out.push(n ? b | 128 : b); } while (n); return out; };
  const section = (id, data) => [id, ...leb(data.length), ...data];
  const text = value => [value.length, ...Buffer.from(value)];
  return Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, ...section(1, [1, 0x60, 0, 0]),
    ...section(2, [1, ...text('env'), ...text('log'), 0, 0]), ...section(3, [2, 0, 0]),
    ...section(7, [1, ...text('run'), 0, 2]), ...section(10, [2, 2, 0, 0x0b, 4, 0, 0x10, 1, 0x0b])]);
}

// One function for the Readable view: a loop that loads, adds and calls an
// import, then code after a return that the lift keeps raw. The import's name
// is markup so the view can be checked to insert captured names as text.
function readableWasm() {
  const leb = n => { const out = []; do { let b = n & 127; n >>>= 7; out.push(n ? b | 128 : b); } while (n); return out; };
  const text = value => [...leb(Buffer.byteLength(value)), ...Buffer.from(value)];
  const section = (id, data) => [id, ...leb(data.length), ...data];
  const body = [1, 1, 0x7f,
    0x03, 0x40,
    0x20, 0, 0x28, 2, 8, 0x41, 1, 0x6a, 0x21, 1,
    0x20, 1, 0x10, 0,
    0x20, 1, 0x20, 0, 0x48, 0x0d, 0,
    0x0b,
    0x20, 1, 0x0f,
    0x41, 7,
    0x0b];
  const names = [1, ...leb(1 + text('<img src=x onerror=alert(1)>').length + 1), 1, 0, ...text('<img src=x onerror=alert(1)>')];
  return Buffer.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
    ...section(1, [2, 0x60, 1, 0x7f, 0, 0x60, 1, 0x7f, 1, 0x7f]),
    ...section(2, [1, ...text('env'), ...text('log'), 0, 0]),
    ...section(3, [1, 1]),
    ...section(5, [1, 0, 1]),
    ...section(7, [1, ...text('readable_run'), 0, 1]),
    ...section(10, [1, ...leb(body.length), ...body]),
    ...section(0, [...text('name'), ...names])]);
}

export {mapFixtureModule, offlineRunnerWasm, dispatcherWasm, ladderWasm, dispatchLoopWasm, loopNestWasm, namedFunctionsWasm, readableWasm};
