"""An owned virtual machine in Wasm, and a stored session that ran it.

`build()` makes a stack machine whose handlers sit in a function table, as
interpreters in pages do, among plain functions that have nothing to do with it.
The module bytes run in the executable model of `tools/wasm-flow`, which writes
the recording the V8 recorder writes, so the session holds a real module and a
real, whole recording of it, and nothing here was captured from anywhere.

What each handler does is known (`Vm.truth`), so a run of the playbook can be
scored. No agent role may read it.
"""

from __future__ import annotations

from dataclasses import dataclass, field
import hashlib
import json
from pathlib import Path
import random
import struct
import sys

WASM_FLOW = Path(__file__).resolve().parents[1] / "wasm-flow"
sys.path.insert(0, str(WASM_FLOW))

import executor  # noqa: E402
import wasmmod  # noqa: E402

# The machine's registers and areas, as byte addresses in memory 0.
PC, SP, HALTED, RIGHT, LEFT, RESULT = 0, 4, 8, 16, 20, 24
LOCALS, STACK, CODE = 64, 1024, 4096
SESSION = "7"
MODULE_A, BYTECODE, MODULE_B = "1", "2", "3"
# The operators a handler may apply to the two values it popped.
OPERATORS = {"add": 0x6A, "sub": 0x6B, "mul": 0x6C, "div_u": 0x6E, "rem_u": 0x70, "and": 0x71, "xor": 0x73,
             "shr_u": 0x76, "eq": 0x46, "ne": 0x47, "lt_u": 0x49, "gt_u": 0x4B, "div_s": 0x6D, "shr_s": 0x75, "lt_s": 0x48}
# A build of another program gives these handlers another constant, so they change and the rest do not.
CHANGED_IN_B = {"mix_0", "mix_1"}


@dataclass
class Vm:
    """One build: its bytes, where each handler is, and the program."""

    wasm: bytes
    handlers: dict[str, int]          # name -> function index
    opcodes: dict[str, int]           # name -> number in the bytecode
    helpers: dict[str, int]
    run: int                          # the dispatcher's function index
    functions: int                    # defined functions
    program: list[int] = field(default_factory=list)

    @property
    def sha256(self) -> str:
        return hashlib.sha256(self.wasm).hexdigest()

    @property
    def truth(self) -> dict[int, str]:
        return {index: name for name, index in self.handlers.items()}


def _load(asm, address):
    return asm.const(address).load()


def _operand(asm):
    """Pushes the word at the program counter and steps over it."""
    _load(asm, PC).load()
    asm.const(PC)
    return _load(asm, PC).const(4).raw(0x6A).store()


def _bodies(changed: bool) -> dict[str, object]:
    """Handler name -> a function that writes its body, given the helpers' indexes."""

    def binary(code, source):
        def body(asm, helper):
            if source == "stack":
                asm.call(helper["pop_right"])
            elif source == "constant":
                asm.const(RIGHT)
                _operand(asm)
                asm.store()
            else:
                asm.const(RIGHT)
                _operand(asm)
                asm.load(LOCALS)
                asm.store()
            asm.call(helper["pop_left"])
            asm.const(RESULT)
            _load(asm, LEFT)
            _load(asm, RIGHT)
            asm.raw(code).store().call(helper["push"])
        return body

    out = {}
    for name, code in OPERATORS.items():
        out[name] = binary(code, "stack")
        out[f"{name}_const"] = binary(code, "constant")
    for index in range(8):
        value = 0x9E37 + index * 0x101 + (0x11 if changed and f"mix_{index}" in CHANGED_IN_B else 0)

        def mix(asm, helper, value=value):
            asm.call(helper["pop_left"]).const(RESULT)
            _load(asm, LEFT).const(value).raw(0x73).const(value | 1).raw(0x6C).store().call(helper["push"])
        out[f"mix_{index}"] = mix

    def push_const(asm, helper):
        asm.const(RESULT)
        _operand(asm)
        asm.store().call(helper["push"])

    def dup(asm, helper):
        asm.call(helper["pop_left"]).const(RESULT)
        _load(asm, LEFT).store().call(helper["push"]).call(helper["push"])

    def drop(asm, helper):
        asm.call(helper["pop_left"])

    def swap(asm, helper):
        asm.call(helper["pop_right"]).call(helper["pop_left"]).const(RESULT)
        _load(asm, RIGHT).store().call(helper["push"]).const(RESULT)
        _load(asm, LEFT).store().call(helper["push"])

    def load_local(asm, helper):
        asm.const(RESULT)
        _operand(asm)
        asm.load(LOCALS).store().call(helper["push"])

    def store_local(asm, helper):
        asm.call(helper["pop_left"])
        _operand(asm)
        _load(asm, LEFT).store(LOCALS)

    def jump(asm, helper):
        asm.const(PC)
        _load(asm, PC).load().store()

    def jump_if_zero(asm, helper):
        asm.call(helper["pop_left"])
        _load(asm, LEFT).raw(0x45).if_().const(PC)
        _load(asm, PC).load().store().else_().const(PC)
        _load(asm, PC).const(4).raw(0x6A).store().end()

    def host_call(asm, helper):
        asm.call(helper["pop_left"]).call(helper["report"])

    def halt(asm, helper):
        asm.const(HALTED).const(1).store()

    out.update(push_const=push_const, dup=dup, drop=drop, swap=swap, load_local=load_local, store_local=store_local,
               jump=jump, jump_if_zero=jump_if_zero, host_call=host_call, halt=halt)
    return out


def _filler(rng: random.Random, size: int) -> bytes:
    """A function that has nothing to do with the machine and never runs."""
    asm = wasmmod.Asm()
    for _ in range(size):
        address = 32768 + 4 * rng.randrange(4000)
        asm.const(address)
        _load(asm, 32768 + 4 * rng.randrange(4000)).const(rng.randrange(1 << 20)).raw(
            rng.choice(list(OPERATORS.values())[:3] + [0x71, 0x73]))
        asm.store()
        if rng.random() < 0.3:
            _load(asm, address).if_().const(address).const(rng.randrange(1000)).store().end()
    return bytes(asm.b)


def _module(bodies: list[bytes], table: list[int], exports: dict[str, int], empty: int = 0) -> bytes:
    """A plain core module: every function is () -> () with four i32 locals. `empty` slots follow the table."""
    vec, uleb, section, name = wasmmod.vec, wasmmod.uleb, wasmmod.section, wasmmod.name
    out = b"\0asm\1\0\0\0"
    out += section(1, vec([bytes([0x60, 0, 0])]))
    out += section(2, vec([name("page") + name("report") + bytes([0]) + uleb(0)]))
    out += section(3, vec([uleb(0)] * len(bodies)))
    out += section(4, vec([bytes([0x70, 0]) + uleb(len(table) + empty)]))
    out += section(5, vec([bytes([0]) + uleb(1)]))
    out += section(7, vec([name(text) + bytes([0]) + uleb(index) for text, index in exports.items()]
                          + [name("memory") + bytes([2, 0])]))
    out += section(9, vec([bytes([0, 0x41, 0, 0x0B]) + vec([uleb(index) for index in table])]))
    codes = [vec([uleb(4) + bytes([0x7F])]) + body + b"\x0b" for body in bodies]
    return out + section(10, vec([uleb(len(code)) + code for code in codes]))


def build(changed: bool = False, filler: int = 160, filler_size: int = 12, seed: int = 11) -> Vm:
    """One build. `changed` shuffles the numbers, adds functions and alters two handlers, as a new
    build of a page's VM does; `filler` functions stand between and after the handlers."""
    rng = random.Random(seed)
    names = list(_bodies(changed))
    order = list(names)
    numbering = random.Random(seed + (1000 if changed else 0))
    numbering.shuffle(order)
    # The unrelated functions are the same in both builds; the new build has a few more in front.
    layout: list[tuple[str, object]] = [("filler", _filler(rng, filler_size)) for _ in range(filler // 2)]
    if changed:
        extra = random.Random(seed + 7)
        layout = [("filler", _filler(extra, filler_size)) for _ in range(5)] + layout
    layout += [("helper", text) for text in ("push", "pop_left", "pop_right", "run")]
    placed = list(names)
    random.Random(seed + 3).shuffle(placed)
    for text in placed:
        layout.append(("handler", text))
        if rng.random() < 0.4:
            layout.append(("filler", _filler(rng, filler_size)))
    layout += [("filler", _filler(rng, filler_size)) for _ in range(filler - filler // 2)]
    index = {text: position + 1 for position, (kind, text) in enumerate(layout) if kind != "filler"}
    helper = {text: index[text] for text in ("push", "pop_left", "pop_right")} | {"report": 0}

    def pop(register):
        asm = wasmmod.Asm().const(SP)
        _load(asm, SP).const(4).raw(0x6B).store().const(register)
        return bytes(_load(asm, SP).load().store().b)

    push = wasmmod.Asm()
    _load(push, SP)
    _load(push, RESULT).store().const(SP)
    _load(push, SP).const(4).raw(0x6A).store()
    run = wasmmod.Asm().block().loop()
    _load(run, HALTED).br_if(1)
    _operand(run)
    run.call_indirect().br(0).end().end()
    fixed = {"push": bytes(push.b), "pop_left": pop(LEFT), "pop_right": pop(RIGHT), "run": bytes(run.b)}
    writers = _bodies(changed)
    bodies = []
    for kind, text in layout:
        if kind == "filler":
            bodies.append(text)
        elif kind == "helper":
            bodies.append(fixed[text])
        else:
            asm = wasmmod.Asm()
            writers[text](asm, helper)
            bodies.append(bytes(asm.b))
    opcodes = {text: number for number, text in enumerate(order)}
    vm = Vm(_module(bodies, [index[text] for text in order], {"run": index["run"]}),
            {text: index[text] for text in names}, opcodes, helper, index["run"], len(bodies))
    vm.program = _program(vm)
    return vm


def _program(vm: Vm) -> list[int]:
    """A loop that uses most handlers. `never_run` names the ones it leaves out."""
    number, words = vm.opcodes, []

    def emit(text, *operands):
        words.extend([number[text], *operands])
    emit("push_const", 40)
    emit("store_local", 0)
    emit("push_const", 0x5EED)
    emit("store_local", 4)
    top = CODE + 4 * len(words)
    emit("load_local", 0)
    emit("jump_if_zero", 0)
    leave = len(words) - 1
    emit("load_local", 4)
    for index in range(8):
        emit(f"mix_{index}")
    for text in OPERATORS:
        if text in never_run():
            continue
        emit("dup")
        emit("push_const", 3 + len(words) % 7)
        emit(text)
        emit("xor")
        if f"{text}_const" not in never_run():
            emit(f"{text}_const", 5 + len(words) % 11)
        emit("load_local", 4)
        emit("add")
    emit("push_const", 1)
    emit("swap")
    emit("store_local", 4)
    emit("drop")
    emit("load_local", 0)
    emit("sub_const", 1)
    emit("store_local", 0)
    emit("jump", top)
    words[leave] = CODE + 4 * len(words)
    emit("load_local", 4)
    emit("host_call")
    emit("halt")
    return words


def never_run() -> set[str]:
    """Handlers the program holds no use of, so nothing observed can back a claim about them."""
    return {"gt_u", "gt_u_const", "rem_u_const", "eq_const"}


def record(vm: Vm) -> tuple[list[int], int]:
    """Runs the program in the model and returns the recording's words and the dispatch count."""
    world = executor.World()
    module = wasmmod.parse_module(vm.wasm)
    instance = world.instantiate(module, [("host", lambda *_: None)])
    struct.pack_into("<2I", instance.mem, PC, CODE, STACK)
    struct.pack_into(f"<{len(vm.program)}I", instance.mem, CODE, *vm.program)
    world.call_export(instance, vm.run)
    site = next(offset for offset, op in module.funcs[vm.run - 1].ops.items() if op.code == wasmmod.CALL_INDIRECT)
    dispatches = sum(1 for _, function, offset in world.truth if function == vm.run and offset == site)
    # stream_end names its own word index; a word still taking decisions is stored before it.
    world.rec(0x08, 1, len(world.st.final()))
    words = world.st.final()
    # stream_begin: a time, version and thread facts, isolate, script id base, coverage. No JavaScript ran, and none
    # could have run unrecorded, so both control flow bits are set and the input bit is not.
    words[1:5] = [1_000, 0x000F_0007_0001_0002, 0xABCD, 3]
    return words, dispatches


def write_session(root: Path, builds: list[Vm], extra_modules: list[bytes] = ()) -> dict:
    """Writes the stores and the recording of a finished session under `root`."""
    blobs = root / "artifacts/blobs"
    blobs.mkdir(parents=True)
    rows = []

    def artifact(identifier, kind, data, mime, origin):
        digest = hashlib.sha256(data).hexdigest()
        (blobs / f"{digest}.bin").write_bytes(data)
        rows.append({"protocol_version": 1, "artifact_id": identifier, "session_id": SESSION, "navigation_id": "1",
                     "frame_id": "1", "parent_artifact_id": "0", "creator_event_id": "0", "kind": kind,
                     "execution_context_id": "3", "capture_origin": origin, "url": f"http://127.0.0.1:8080/owned-vm-{identifier}.bin",
                     "mime_type": mime, "byte_size": len(data), "sha256": digest, "sensitive": False,
                     "content_path": f"blobs/{digest}.bin"})
        return digest
    wasm = "application/wasm"
    artifact(MODULE_A, "wasm", builds[0].wasm, wasm, "network_response")
    program = struct.pack(f"<{len(builds[0].program)}I", *builds[0].program)
    artifact(BYTECODE, "bytecode_buffer", program, "application/octet-stream", "runtime_typed_array")
    if len(builds) > 1:
        artifact(MODULE_B, "wasm", builds[1].wasm, wasm, "network_response")
    for position, data in enumerate(extra_modules):
        artifact(str(10 + position), "wasm", data, wasm, "network_response")
    (root / "artifacts/manifest.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
    (root / "events.jsonl").write_bytes(b"")
    words, dispatches = record(builds[0])
    body = struct.pack(f"<{len(words)}Q", *words)
    header = b"REBCHNK1" + struct.pack("<2I4Q", 1, 0, 1, 0, 0, len(words))
    chunk = root / "recording/streams/1/0.rebr"
    chunk.parent.mkdir(parents=True)
    chunk.write_bytes(header.ljust(64, b"\0") + body)
    manifest = {"schema": "reb-recording-manifest-v1", "session_id": SESSION, "closed": True, "incomplete": [],
                "streams": [{"stream": 1, "process_id": 501, "thread_id": 7, "thread_kind": 1, "state": "ended",
                             "words": len(words), "discarded_words": 0,
                             "chunks": [{"words": len(words), "sha256": hashlib.sha256(body).hexdigest()}]}]}
    (root / "recording/manifest.json").write_text(json.dumps(manifest))
    return {"dispatches": dispatches, "words": len(words)}
