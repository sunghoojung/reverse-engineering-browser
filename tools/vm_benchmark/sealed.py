"""c12: a Wasm interpreter whose program can only be read with the machine's own state.

Built on `agent_swarm/owned_vm.py`: anonymous handlers in a function table, among
functions that have nothing to do with it. Each word of the program is encrypted
with a chain over the words before it and with a seal that the program itself
computes from a browser value and a value the page fetched. The table slot a word
selects also depends on that key.
"""

from __future__ import annotations

from dataclasses import dataclass
import itertools
import random

from agent_swarm import owned_vm
from agent_swarm.owned_vm import CODE, HALTED, LEFT, LOCALS, PC, RESULT, RIGHT, SP, _load
import wasmmod

from . import words as vocabulary

CHAIN, SEAL, WORD, USED = 12, 28, 32, 36
CORES, TOKEN, LENGTH, INPUT = 128, 132, 136, 256
LIMIT = 16                                        # longer inputs take the branch the demo never takes
FACTOR, GOLDEN, PRIME = 1000003, 0x9E3779B1, 16777619

# Ways to write one operation, as instructions over the popped values in LEFT and RIGHT.
_A, _B = [("a",)], [("b",)]
_NOT = [-1, 0x73]
FORMS = {
    "add": [_A + _B + [0x6A], _A + [0] + _B + [0x6B, 0x6B], _A + _B + [0x73] + _A + _B + [0x71, 1, 0x74, 0x6A]],
    "sub": [_A + _B + [0x6B], _A + _B + _NOT + [0x6A, 1, 0x6A]],
    "xor": [_A + _B + [0x73], _A + _B + [0x72] + _A + _B + [0x71, 0x6B], _A + _B + [0x72] + _A + _B + [0x71] + _NOT + [0x71]],
    "and": [_A + _B + [0x71], _A + _NOT + _B + _NOT + [0x72] + _NOT],
    "mul": [_A + _B + [0x6C], [("b",), ("a",), 0x6C]],
    "rem_u": [_A + _B + [0x70], _A + _A + _B + [0x6E] + _B + [0x6C, 0x6B]],
    "shr_u": [_A + _B + [0x76]],
    "lt_u": [_A + _B + [0x49], _B + _A + [0x4B]],
    "eq": [_A + _B + [0x46], _A + _B + [0x73, 0x45]],
}
# Words for the operations `words.owned` does not name.
EXTRA = {"peek": "load_variable|move", "seal": "store_variable|move|other", "char": "load_variable|get_property|move",
         "len": "length|load_variable", "emit": "host_call|call", "jz": "jump_if", "jnz": "jump_if",
         "load": "load_variable|move", "store": "store_variable|move", "over": "duplicate|load_variable|move",
         "mix": "mix"}
TAKES = {"push", "load", "store", "jump", "jz", "jnz", "peek"}
FUSED = [("push", "add"), ("push", "rem_u"), ("push", "mul"), ("push", "xor"), ("load", "xor"), ("load", "add"),
         ("lt_u", "jz"), ("dup", "add"), ("push", "shr_u")]


def accepted(op: str) -> list[str]:
    """The answers for one handler: a word, or `a+b` for two operations. Where the first only
    fetches or copies a value, the second word alone is right too."""
    parts = [EXTRA.get(part, "|".join(vocabulary.owned(part))).split("|") for part in op.split("+")]
    found = ["+".join(chosen) for chosen in itertools.product(*parts)]
    found += parts[1] if len(parts) == 2 and op.split("+")[0] in ("push", "load", "dup") else []
    return vocabulary.or_inverse(found) if op.endswith("+jz") else found


def _emit(asm, code: list) -> None:
    for item in code:
        if isinstance(item, tuple):
            _load(asm, LEFT if item[0] == "a" else RIGHT)
        elif item < 0 or item in (0, 1):
            asm.const(item)
        else:
            asm.raw(item)


def _bodies() -> list[tuple[str, str, object]]:
    """(operation, name, body writer) for every handler of the table."""
    def operand(asm):
        return _load(asm, WORD)

    def result(asm, helper, code):
        asm.const(RESULT)
        _emit(asm, code)
        asm.store().call(helper["push"])

    def binary(code):
        def body(asm, helper):
            asm.call(helper["pop_right"]).call(helper["pop_left"])
            result(asm, helper, code)
        return body

    def fused(first, code=None):
        def body(asm, helper):
            if first == "push":
                asm.const(RIGHT)
                operand(asm).store()
            elif first == "load":
                asm.const(RIGHT)
                operand(asm).const(2).raw(0x74).load(LOCALS).store()
            else:
                asm.call(helper["pop_left"]).const(RIGHT)
                _load(asm, LEFT).store().call(helper["push_left"])
            asm.call(helper["pop_left"])
            result(asm, helper, code)
        return body

    def mix(value):
        def body(asm, helper):
            asm.call(helper["pop_left"]).const(RESULT)
            _load(asm, LEFT).const(value).raw(0x73).const(value | 1).raw(0x6C).store().call(helper["push"])
        return body

    def jump_to(asm):
        asm.const(PC)
        operand(asm).store()
        asm.const(CHAIN)
        operand(asm).const(GOLDEN - (1 << 32)).raw(0x6C).store()

    def branch(when_zero):
        def body(asm, helper):
            asm.call(helper["pop_left"])
            _load(asm, LEFT)
            if when_zero:
                asm.raw(0x45)
            asm.if_()
            jump_to(asm)
            asm.end()
        return body

    def lt_jz(asm, helper):
        asm.call(helper["pop_right"]).call(helper["pop_left"])
        _load(asm, LEFT)
        _load(asm, RIGHT).raw(0x49, 0x45).if_()
        jump_to(asm)
        asm.end()

    def push(asm, helper):
        asm.const(RESULT)
        operand(asm).store().call(helper["push"])

    def peek(asm, helper):
        asm.const(RESULT)
        operand(asm).load().store().call(helper["push"])

    def load(asm, helper):
        asm.const(RESULT)
        operand(asm).const(2).raw(0x74).load(LOCALS).store().call(helper["push"])

    def store(asm, helper):
        asm.call(helper["pop_left"])
        operand(asm).const(2).raw(0x74)
        _load(asm, LEFT).store(LOCALS)

    def seal(asm, helper):
        asm.call(helper["pop_left"]).const(SEAL)
        _load(asm, LEFT).store()

    def char(asm, helper):
        asm.call(helper["pop_left"]).const(RESULT)
        _load(asm, LEFT).raw(0x2D, 0).raw(*wasmmod.uleb(INPUT)).store().call(helper["push"])

    def length(asm, helper):
        asm.const(RESULT)
        _load(asm, LENGTH).store().call(helper["push"])

    def dup(asm, helper):
        asm.call(helper["pop_left"]).call(helper["push_left"]).call(helper["push_left"])

    def drop(asm, helper):
        asm.call(helper["pop_left"])

    def swap(asm, helper):
        asm.call(helper["pop_right"]).call(helper["pop_left"]).const(RESULT)
        _load(asm, RIGHT).store().call(helper["push"]).call(helper["push_left"])

    def over(asm, helper):
        asm.call(helper["pop_right"]).call(helper["pop_left"]).call(helper["push_left"]).const(RESULT)
        _load(asm, RIGHT).store().call(helper["push"]).call(helper["push_left"])

    def emit_value(asm, helper):
        asm.call(helper["pop_left"]).call(helper["report"])

    def halt(asm, helper):
        asm.const(HALTED).const(1).store()

    out = [(op, f"{op}~{i}", binary(code)) for op, codes in FORMS.items() for i, code in enumerate(codes)]
    for first, second in FUSED:
        if second == "jz":
            out.append(("lt_u+jz", "lt_u+jz", lt_jz))
            continue
        out += [(f"{first}+{second}", f"{first}+{second}~{i}", fused(first, code))
                for i, code in enumerate(FORMS[second][:2])]
    out += [("mix", f"mix~{i}", mix(0x9E37 + i * 0x2F1)) for i in range(49)]
    out += [(name, name, body) for name, body in (
        ("push", push), ("peek", peek), ("load", load), ("store", store), ("jump", lambda asm, helper: jump_to(asm)),
        ("jz", branch(True)), ("jnz", branch(False)), ("seal", seal), ("char", char), ("len", length), ("dup", dup),
        ("drop", drop), ("swap", swap), ("over", over), ("emit", emit_value), ("halt", halt))]
    return out


@dataclass
class Machine:
    wasm: bytes
    run: int                      # the dispatcher's function index
    handlers: list[tuple[str, str]]     # table slot -> (operation, name)
    words: list[int]              # the encrypted program
    listing: list[dict]
    seal: int


def program() -> str:
    """The checksum programs/sealed.js computes. `round` is one step of the hash over one character."""
    def rounds(steps: list[tuple[str, int]]) -> str:
        lines = []
        for op, k in steps:
            if op == "mix":
                lines.append(f"load 0 ; mix {k} ; store 0")
            elif op == "shift":
                lines.append(f"load 0 ; dup ; push {k} ; shr_u ; xor ; store 0")
            elif op == "with":
                lines.append(f"load 0 ; load 2 ; {['add', 'xor', 'mul'][k]} ; store 0")
            elif op == "low":
                lines.append(f"load 0 ; dup ; push {k} ; and ; add ; store 0")
            elif op == "less":
                lines.append(f"load 0 ; load 2 ; push {k} ; lt_u ; load 0 ; push {k} ; rem_u ; load 2 ; eq ; add ; "
                             "add ; store 0")
            else:
                lines.append(f"load 0 ; push {k} ; {op} ; store 0")
        return "\n".join(lines)
    return f"""
    peek {CORES} ; push {FACTOR} ; mul ; peek {TOKEN} ; add ; seal ; jump start
    start: push 5 ; store 0 ; push 0 ; store 1 ; jump top
    top: load 1 ; len ; lt_u ; jz done
    load 1 ; char ; store 2
    {rounds(EVERY)}
    push {LIMIT} ; len ; lt_u ; jz short
    {rounds(LATE)}
    jump short
    short: load 1 ; push 1 ; add ; store 1 ; jump top
    done: load 0 ; emit ; load 0 ; load 1 ; swap ; over ; drop ; add ; push 9973 ; rem_u ; emit ; halt
    """


# The rounds, as (kind, constant). programs/sealed.js is written from these tables.
EVERY = [("mul", 33), ("with", 0), ("mix", 3), ("shift", 7), ("add", 4211), ("xor", 61681), ("with", 1),
         ("mix", 11), ("sub", 977), ("low", 4095), ("with", 2), ("less", 97), ("shift", 11), ("mix", 27)]
LATE = [("mul", 2741), ("mix", 19), ("sub", 12007), ("with", 1), ("shift", 3)]


def build(seed: int = 121, filler: int = 120, trace: int = 0) -> Machine:
    """One build. With `trace` the dispatcher also writes each instruction's offset at that address,
    for the tests and the answer; the served module never does."""
    rng = random.Random(seed)
    table = _bodies()
    rng.shuffle(table)
    count = len(table)
    helper_names = ("push", "pop_left", "pop_right", "push_left", "fetch", "run")
    layout: list[tuple[str, object]] = [("filler", owned_vm._filler(rng, 10)) for _ in range(filler // 2)]
    layout += [("helper", name) for name in helper_names]
    placed = list(range(count))
    rng.shuffle(placed)
    for slot in placed:
        layout.append(("handler", slot))
        if rng.random() < 0.4:
            layout.append(("filler", owned_vm._filler(rng, 10)))
    layout += [("filler", owned_vm._filler(rng, 10)) for _ in range(filler - filler // 2)]
    index = {name: at + 1 for at, (kind, name) in enumerate(layout) if kind != "filler"}
    helper = {name: index[name] for name in helper_names} | {"report": 0}

    fixed = {}
    for name, register in (("pop_left", LEFT), ("pop_right", RIGHT)):
        asm = wasmmod.Asm().const(SP)
        _load(asm, SP).const(4).raw(0x6B).store().const(register)
        fixed[name] = _load(asm, SP).load().store().b
    for name, source in (("push", RESULT), ("push_left", LEFT)):
        asm = wasmmod.Asm()
        _load(asm, SP)
        _load(asm, source).store().const(SP)
        _load(asm, SP).const(4).raw(0x6A).store()
        fixed[name] = asm.b
    fetch = wasmmod.Asm().const(USED)
    _load(fetch, CHAIN)
    _load(fetch, SEAL).raw(0x73).store().const(WORD)
    _load(fetch, PC).const(2).raw(0x74).load(CODE)
    _load(fetch, USED).raw(0x73).store().const(CHAIN)
    _load(fetch, CHAIN)
    _load(fetch, WORD).raw(0x73).const(PRIME).raw(0x6C).store().const(PC)
    _load(fetch, PC).const(1).raw(0x6A).store()
    fixed["fetch"] = fetch.b
    run = wasmmod.Asm().block().loop()
    _load(run, HALTED).br_if(1)
    if trace:       # one byte for each instruction offset that is executed
        _load(run, PC).const(1).raw(0x3A, 0).raw(*wasmmod.uleb(trace))
    run.call(helper["fetch"])
    _load(run, WORD)
    _load(run, USED).const(8).raw(0x76, 0x6A).const(count).raw(0x70)
    run.call_indirect().br(0).end().end()
    fixed["run"] = run.b

    bodies = []
    for kind, what in layout:
        if kind == "filler":
            bodies.append(what)
        elif kind == "helper":
            bodies.append(bytes(fixed[what]))
        else:
            asm = wasmmod.Asm()
            if any(part in TAKES for part in table[what][0].split("+")):
                asm.call(helper["fetch"])      # the operand, with the next step of the chain
            table[what][2](asm, helper)
            bodies.append(bytes(asm.b))
    handlers = [(op, name) for op, name, _ in table]
    wasm = owned_vm._module(bodies, [index[slot] for slot in range(count)], {"run": index["run"]})
    seal = rng.randrange(1 << 32)
    words, listing = encrypt(program(), handlers, seal, rng)
    return Machine(wasm, index["run"], handlers, words, listing, seal)


def encrypt(text: str, handlers: list[tuple[str, str]], seal: int, rng: random.Random) -> tuple[list[int], list[dict]]:
    """Assembles `op operand` steps into the words the page holds. A label is reached only by a
    jump, which restarts the chain from its offset; adjacent steps that a handler does together
    become one, and each use of an operation takes the next of its forms."""
    count = len(handlers)
    forms: dict[str, list[int]] = {}
    for slot, (op, _) in enumerate(handlers):
        forms.setdefault(op, []).append(slot)
    steps = [step.split() for step in text.replace("\n", ";").split(";")]
    joined: list[tuple[str, str | None, bool]] = []      # operation, operand, starts a label
    labels: dict[str, int] = {}
    pending: list[str] = []
    offset, at = 0, 0
    steps = [step for step in steps if step]
    turns: dict[str, int] = {}
    while at < len(steps):
        step = steps[at]
        while step and step[0].endswith(":"):
            pending.append(step.pop(0)[:-1])
        first, operand = step[0], step[1] if len(step) > 1 else None
        following = steps[at + 1] if at + 1 < len(steps) else [""]
        pair = f"{first}+{following[0]}"
        if pair in forms and not following[0].endswith(":") and rng.random() < 0.6:
            first, operand = pair, operand or (following[1] if len(following) > 1 else None)
            at += 1
        for label in pending:
            labels[label] = offset
        joined.append((first, operand, bool(pending)))
        pending = []
        offset += 2 if any(part in TAKES for part in first.split("+")) else 1
        at += 1

    words: list[int] = []
    listing: list[dict] = []
    chain, key = 0, 0

    def put(plain: int) -> None:
        nonlocal chain
        words.append(plain ^ chain ^ key)
        chain = ((chain ^ plain) * PRIME) & 0xFFFFFFFF

    for op, operand, is_label in joined:
        if op.startswith("mix"):
            slot = handlers.index(("mix", f"mix~{operand}"))
            operand = None
        else:
            turns[op] = turns.get(op, rng.randrange(8)) + 1
            slot = forms[op][turns[op] % len(forms[op])]
        if is_label:
            chain = (len(words) * GOLDEN) & 0xFFFFFFFF
        mixed = (chain ^ key) >> 8
        stored = (slot - mixed) % count + count * rng.randrange(4)
        line = {"offset": len(words), "opcode": slot, "name": op, "stored": stored}
        put(stored)
        if operand is not None:
            line["operand"] = labels[operand] if operand in labels else int(operand)
            put(line["operand"])
        listing.append(line)
        if op == "seal":
            key = seal
    return words, listing
