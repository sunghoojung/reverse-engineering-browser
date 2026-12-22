"""The owned page of the twin-run check: two small interpreters that time themselves.

One page runs the same bytecode through a JavaScript `switch` loop (`/twin/vm.js`)
and a Wasm `br_table` loop (`/twin/vm.wasm`), times both and a third loop that
dispatches nothing with `performance.now()` and `Date.now()`, counts its steps
and posts what it saw to the server that served it. It also times as many calls
of an empty Wasm loop from JavaScript, which is what entering a Wasm function
costs, and the same Wasm interpreter in a dedicated worker. `expected_token` runs the
same program in Python, so a run can be right and not only repeatable.

`/twin/watchful.html` is the positive control. It is the same page, but when an
interpreter looks slow beside its plain loop it takes another path: it fetches
`/twin/decoy.json` and reports another token. A judge that cannot see that page
change its behavior would prove nothing about any other page.
"""

from __future__ import annotations

import hashlib
import json

from live_acceptance.binary import MAGIC, _name, _section, _uleb, _vec
from live_acceptance.fixture import Fixture, bytes_response, text_response
from live_acceptance.pages import document

ADD, SHIFT_XOR, MULTIPLY, FOLD, LOOP, HALT = range(6)
SEED = 0x1234ABCD
ROUNDS = 1000
LAPS = 20
# One instruction is [opcode, operand].
PROGRAM = [[ADD, 0x9E3779B9 - 2**32], [SHIFT_XOR, 15], [MULTIPLY, 0x2C1B3C6D], [FOLD, 5], [LOOP, 0], [HALT, 0]]
STEPS_PER_LAP = ROUNDS * 5 + 1
# How many times the plain loop's time either interpreter must take before the
# watchful page takes its other path. Uncaptured runs of the v0.6.0 Brave stay
# under 6, its default capture's Wasm samples and an armed switch are over 15.
WATCHFUL_RATIO = 10
# A cross-origin isolated page reads performance.now() in 5 us steps, not 100 us,
# and the unobserved loops take well under a millisecond.
ISOLATED = [("Cross-Origin-Opener-Policy", "same-origin"), ("Cross-Origin-Embedder-Policy", "require-corp")]
PATHS = ("/twin/index.html", "/twin/watchful.html")

VM_SOURCE = """\
// Repository-owned fixture (tools/twin_runs/fixture.py): a switch interpreter.
'use strict';
function runSwitch(program, seed, rounds, count) {
  let pc = 0, a = seed | 0, b = 0, n = rounds, steps = 0;
  for (;;) {
    const operand = program[pc + 1];
    steps++;
    switch (program[pc]) {
      case 0: a = (a + operand) | 0; pc += 2; break;
      case 1: a ^= a >>> operand; pc += 2; break;
      case 2: a = Math.imul(a, operand); pc += 2; break;
      case 3: b ^= a; b = (b << operand) | (b >>> (32 - operand)); pc += 2; break;
      case 4: n--; pc = n > 0 ? operand * 2 : pc + 2; break;
      default: count.steps += steps; return b;
    }
  }
}
// The same arithmetic with nothing to dispatch on.
function runPlain(seed, turns) {
  let a = seed | 0;
  for (let i = 0; i < turns; i++) { a = Math.imul(a ^ (a >>> 15), 0x2c1b3c6d); a = (a + i) | 0; }
  return a;
}
"""

WORKER_SOURCE = """\
// Repository-owned fixture (tools/twin_runs/fixture.py): the Wasm interpreter in a worker.
'use strict';
onmessage = ({data: {module, program, laps, rounds, seed}}) => {
  const {exports} = new WebAssembly.Instance(module);
  new Int32Array(exports.memory.buffer).set(program);
  const start = performance.now();
  let value = seed;
  for (let i = 0; i < laps; i++) value = exports.run(value, rounds) ^ i;
  postMessage({value, performance_ms: +(performance.now() - start).toFixed(4)});
};
"""

PAGE_SCRIPT = """\
const LAPS = %(laps)d, ROUNDS = %(rounds)d, SEED = %(seed)d, WATCHFUL = %(watchful)s;
function timed(lap) {
  const date = Date.now(), start = performance.now(), laps = [];
  let previous = start, value = SEED;
  for (let i = 0; i < LAPS; i++) {
    value = lap(value) ^ i;
    const now = performance.now();
    laps.push(+(now - previous).toFixed(4));
    previous = now;
  }
  return {value, timing: {performance_ms: +(previous - start).toFixed(4), date_ms: Date.now() - date, laps}};
}
(async () => {
  const program = (await (await fetch('/twin/program.json')).json()).flat();
  const {module, instance} = await WebAssembly.instantiateStreaming(fetch('/twin/vm.wasm'));
  new Int32Array(instance.exports.memory.buffer).set(program);
  const count = {steps: 0};
  // One unmeasured pass, so a first compile is not in the plain loop's time.
  runPlain(SEED, 5000);
  const plain = timed(value => runPlain(value, %(steps)d));
  const js = timed(value => runSwitch(program, value, ROUNDS, count));
  const wasm = timed(value => instance.exports.run(value, ROUNDS));
  const calls = timed(value => {
    for (let i = 0; i < %(steps)d; i++) value = instance.exports.call(value);
    return value;
  });
  const worker = new Worker('/twin/worker.js');
  const elsewhere = await new Promise((resolve, reject) => {
    worker.onmessage = event => resolve(event.data);
    worker.onerror = event => reject(event.message);
    worker.postMessage({module, program, laps: LAPS, rounds: ROUNDS, seed: SEED});
  });
  worker.terminate();
  if (elsewhere.value !== wasm.value) throw new Error('the worker computed another value');
  let token = [js.value, wasm.value].map(v => (v >>> 0).toString(16).padStart(8, '0')).join('');
  const slow = Math.max(js.timing.performance_ms, wasm.timing.performance_ms)
    / Math.max(plain.timing.performance_ms, 0.01);
  let path = 'open';
  if (WATCHFUL && slow > %(ratio)d) {
    path = 'decoy';
    token = (await (await fetch('/twin/decoy.json')).json()).token;
  }
  await fetch('/twin/report', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify({
    token, path, steps: {js: count.steps, wasm: instance.exports.steps.value},
    timings: {plain: plain.timing, js: js.timing, wasm: wasm.timing, calls: calls.timing,
      worker: {performance_ms: elsewhere.performance_ms}},
  })});
})().catch(error => fetch('/twin/report', {method: 'POST', body: JSON.stringify({error: String(error)})}));
"""


def page(watchful: bool) -> str:
    script = PAGE_SCRIPT % {"laps": LAPS, "rounds": ROUNDS, "seed": SEED, "steps": STEPS_PER_LAP,
                            "ratio": WATCHFUL_RATIO, "watchful": "true" if watchful else "false"}
    return document("twin run", f'<script src="/twin/vm.js"></script>\n<script>\n{script}</script>')


def _sleb(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        done = (value == 0 and not byte & 0x40) or (value == -1 and byte & 0x40)
        out.append(byte | (0 if done else 0x80))
        if done:
            return bytes(out)


def module() -> bytes:
    """`run(seed, rounds)`: the program at address 0 through one br_table loop.

    `call(value)` adds 3 behind a `br_if` that changes nothing: V8 inlines a
    body without a branch into the JavaScript that calls it, and then no Wasm
    function is entered. It has no `br_table`, which capture would sample.
    """
    seed, rounds, pc, b, operand = range(5)

    def get(index: int) -> bytes:
        return b"\x20" + _uleb(index)

    def put(index: int) -> bytes:
        return b"\x21" + _uleb(index)

    def const(value: int) -> bytes:
        return b"\x41" + _sleb(value)

    def load(offset: int) -> bytes:
        return b"\x28\x02" + _uleb(offset)

    advance = get(pc) + const(8) + b"\x6a" + put(pc)

    def again(depth: int) -> bytes:
        return b"\x0c" + _uleb(depth)

    handlers = [
        get(seed) + get(operand) + b"\x6a" + put(seed) + advance + again(5),
        get(seed) + get(seed) + get(operand) + b"\x76\x73" + put(seed) + advance + again(4),
        get(seed) + get(operand) + b"\x6c" + put(seed) + advance + again(3),
        get(b) + get(seed) + b"\x73" + get(operand) + b"\x77" + put(b) + advance + again(2),
        # rounds -= 1; pc = rounds > 0 ? operand * 8 : pc + 8
        (get(rounds) + const(1) + b"\x6b\x22" + _uleb(rounds) + const(0) + b"\x4a"
         + b"\x04\x40" + get(operand) + const(8) + b"\x6c" + put(pc) + b"\x05" + advance + b"\x0b" + again(1)),
    ]
    # loop { block x6 { br_table } handler 0 } ... ; the last block's end is halt.
    code = b"\x03\x40" + b"\x02\x40" * 6
    code += get(pc) + load(4) + put(operand)
    code += b"\x23\x00" + const(1) + b"\x6a\x24\x00"  # steps += 1
    code += get(pc) + load(0) + b"\x0e\x05" + bytes(range(5)) + b"\x05"
    for index in range(5):
        code += b"\x0b" + handlers[index]
    code += b"\x0b\x0b" + get(b)
    body = _vec([b"\x03\x7f"]) + code + b"\x0b"
    call = _vec([]) + b"\x02\x40" + get(0) + b"\x45\x0d\x00\x0b" + get(0) + const(3) + b"\x6a\x0b"
    return b"".join([
        MAGIC,
        _section(1, _vec([b"\x60\x02\x7f\x7f\x01\x7f", b"\x60\x01\x7f\x01\x7f"])),
        _section(3, _vec([b"\x00", b"\x01"])),
        _section(5, _vec([b"\x00\x01"])),
        _section(6, _vec([b"\x7f\x01\x41\x00\x0b"])),
        _section(7, _vec([_name("run") + b"\x00\x00", _name("memory") + b"\x02\x00", _name("steps") + b"\x03\x00",
                          _name("call") + b"\x00\x01"])),
        _section(10, _vec([_uleb(len(body)) + body, _uleb(len(call)) + call])),
    ])


def _lap(seed: int, rounds: int) -> tuple[int, int]:
    pc, a, b, steps = 0, seed & 0xFFFFFFFF, 0, 0
    while True:
        opcode, operand = PROGRAM[pc]
        steps += 1
        pc += 1
        if opcode == ADD:
            a = (a + operand) & 0xFFFFFFFF
        elif opcode == SHIFT_XOR:
            a ^= a >> operand
        elif opcode == MULTIPLY:
            a = a * operand & 0xFFFFFFFF
        elif opcode == FOLD:
            b ^= a
            b = (b << operand | b >> (32 - operand)) & 0xFFFFFFFF
        elif opcode == LOOP:
            rounds -= 1
            if rounds > 0:
                pc = operand
        else:
            return b, steps


def expected_token() -> str:
    value = SEED
    for lap in range(LAPS):
        value = _lap(value, ROUNDS)[0] ^ lap
    # The JavaScript and the Wasm interpreter run the same program.
    return f"{value:08x}" * 2


EXPECTED_STEPS = {"js": STEPS_PER_LAP * LAPS, "wasm": STEPS_PER_LAP * LAPS}
DECOY_TOKEN = "decoy-decoy-0000"


def dispatch_sites() -> str:
    """The site file that arms the fixture's own `switch`, in the spelling Brave reads."""
    units = VM_SOURCE.encode("utf-16-le")
    raw = VM_SOURCE.encode()
    anchor = VM_SOURCE.index("switch (")
    site = {"anchor_offset": anchor, "artifact_id": "1", "artifact_sha256": hashlib.sha256(raw).hexdigest(),
            "byte_offset": len(VM_SOURCE[:anchor].encode()), "shape": "switch",
            "source_length": len(units) // 2, "source_sha256": hashlib.sha256(units).hexdigest()}
    return json.dumps({"sites": [site], "version": 1}, sort_keys=True, separators=(",", ":"))


def build() -> Fixture:
    fixture = Fixture()
    for path, watchful in zip(PATHS, (False, True)):
        fixture.page(path, page(watchful), ISOLATED)
    fixture.script("/twin/vm.js", VM_SOURCE)
    fixture.script("/twin/worker.js", WORKER_SOURCE, ISOLATED[1:])
    wasm = module()
    fixture.route("/twin/vm.wasm", lambda _request: bytes_response(wasm, "application/wasm"))
    fixture.route("/twin/program.json", lambda _request: text_response(json.dumps(PROGRAM), "application/json"))
    fixture.route("/twin/decoy.json",
                  lambda _request: text_response(json.dumps({"token": DECOY_TOKEN}), "application/json"))
    fixture.route("/twin/report", lambda _request: text_response("ok", "text/plain"))
    return fixture
