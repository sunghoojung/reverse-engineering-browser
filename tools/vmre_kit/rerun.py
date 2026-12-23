"""The program of a Wasm machine that makes its own numbers as it runs, from one more run of the module offline.

Some machines decrypt each word with what they computed so far. No captured bytes hold what their handlers see, and a
recording has no values. `run_wasm_function` runs the captured module again in the backend's own interpreter, with every
import stubbed and the inputs named here, and keeps what stood in memory at the places this reads from the code: where
the machine chooses, and where a word has just been read. The recorded or sampled order says whether the inputs were the page's."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field
import re
import struct
from typing import NamedTuple

from . import wasmcode
from .machines import Machine, Step
from .programs import literals, saved_buffers
from .session import Row, Session
from .wasmbytes import Unread

STORE = re.compile(r"i32\.store\((\d+)(?:, offset (\d+))?\) = (.*)")
LIMITS = {"fuel": 10_000_000_000, "memory_pages": 1024, "deadline_ms": 10_000}
PAGE = 32_768


class Reads(NamedTuple):
    """How a machine reads its program, when its counter and the word it read last stand at fixed places in memory."""

    counter: int            # the address of the program counter
    step: int               # what one read adds to it
    word: int               # the address where the word stands once it was read
    base: int               # the address of the program
    sites: tuple            # module offsets right after a word was read
    functions: tuple        # that read one


@dataclass
class Inputs:
    """What the page gave the machine, as the command line says it."""

    call: str | None = None                         # an export's name or a function's number
    arguments: list = field(default_factory=list)   # i32:5
    writes: list = field(default_factory=list)      # ADDRESS=VALUE, a 4-byte word
    texts: list = field(default_factory=list)       # ADDRESS=TEXT
    words: list = field(default_factory=list)       # ADDRESS=ARTIFACT[:LINE:COLUMN], 4 bytes for each number
    data: list = field(default_factory=list)        # the same, one byte for each number
    imports: list = field(default_factory=list)     # MODULE.FIELD=VALUE[,VALUE]


def _stores(rows: list[Row]) -> dict[int, tuple[int, str]]:
    """What a function puts at fixed addresses: `{address: (line, expression)}`."""
    out = {}
    for at, row in enumerate(rows):
        match = STORE.fullmatch(row.text.strip())
        if match:
            out[int(match[1]) + int(match[2] or 0)] = at, match[3]
    return out


def _fixed(tree: tuple) -> int | None:
    return tree[2][1] + tree[3] if tree[0] == "load" and tree[2][0] == "number" else None


def _tree(text: str) -> tuple | None:
    try:
        return wasmcode.expression(text)
    except wasmcode.Unknown:
        return None


def _read(rows: list[Row], chosen_by: set[int]) -> tuple[Reads, int] | None:
    """How one function reads a word of the program, and the offset right after it did."""
    stores = _stores(rows)
    for word in sorted(chosen_by & set(stores)):
        line, text = stores[word]
        for load, above in wasmcode.loads(_tree(text) or ("number", 0)):
            counter, around = _fixed(load), [node for node in above if node[0] == "load"]
            if counter is None or not around or counter not in stores:
                continue
            moved, step = stores[counter][0], _tree(stores[counter][1])
            if step and step[0] == "op" and step[1] == "+" and _fixed(step[2]) == counter and step[3][0] == "number":
                after, (_, _, address, base) = rows[max(line, moved) + 1].first, around[-1]
                base += address[3][1] if address[0] == "op" and address[1] == "+" and address[3][0] == "number" else 0
                return Reads(counter, step[3][1], word, base, (after,), ()), after
    return None


def reads(session: Session, machine: Machine) -> Reads | None:
    """How the machine reads its program, from its own code and that of its handlers, or None."""
    site = machine.site
    rows = session.read_code(site.artifact, site.function) if site.artifact else None
    if not rows:
        return None
    chosen_by = {address for load, _ in wasmcode.loads(wasmcode.chosen(rows, site.offset))
                 if (address := _fixed(load)) is not None}
    if not chosen_by:
        return None
    functions = [site.function, *wasmcode.called(rows), *machine.helpers,
                 *(handler.key for handler in machine.handlers if isinstance(handler.key, int))]
    imported = session.functions(site.artifact).imported
    found = [(function, *how) for function in dict.fromkeys(functions) if function >= imported
             and (code := session.read_code(site.artifact, function)) and (how := _read(code, chosen_by))]
    if not found:
        return None
    first = found[0][1]
    alike = [(function, after) for function, how, after in found if how[:4] == first[:4]]
    return first._replace(sites=tuple(after for _, after in alike), functions=tuple(function for function, _ in alike))


# What the page gave it

def _split(text: str, flag: str) -> tuple[int, str]:
    address, equals, rest = text.partition("=")
    if not equals or not re.fullmatch(r"\d+|0x[0-9a-fA-F]+", address):
        raise ValueError(f"--{flag} takes ADDRESS=..., not {text}")
    return int(address, 0), rest


def _listed(session: Session, where: str) -> list[int]:
    """The numbers of a script's list or text at `ARTIFACT:LINE:COLUMN`, or the bytes of a saved buffer."""
    artifact, *place = where.split(":")
    found = []
    for one in session.scripts():
        if str(one["artifact_id"]) == artifact:
            script = session.script(one["sha256"])
            found = literals(script, f"script artifact {artifact}") if script else []
    if place:
        found = [buffer for buffer in found if f" at line {place[0]} column {''.join(place[1:])} of" in buffer.source]
    if not found:
        found = [list(one.data) for one in saved_buffers(session) if str(one.artifact["artifact_id"]) == artifact and one.data]
        if found:
            return found[0]
        raise ValueError(f"there is no number list, encoded text or saved buffer at {where}")
    if len(found) > 1:
        raise ValueError(f"artifact {artifact} holds several; add :LINE:COLUMN of one: " + "; ".join(one.source for one in found[:8]))
    return found[0].values


def _written(session: Session, inputs: Inputs) -> list[tuple[int, bytes]]:
    out = []
    for text in inputs.writes:
        address, value = _split(text, "write")
        out.append((address, (int(value, 0) & 0xFFFFFFFF).to_bytes(4, "little")))
    for text in inputs.texts:
        address, value = _split(text, "text")
        out.append((address, value.encode()))
    for flag, size, given in (("words", 4, inputs.words), ("bytes", 1, inputs.data)):
        for text in given:
            address, where = _split(text, flag)
            values = _listed(session, where)
            if not all(-(1 << 8 * size - 1) <= value < 1 << 8 * size for value in values):
                raise ValueError(f"a number of {where} does not fit {size} bytes")
            out.append((address, b"".join((value & (1 << 8 * size) - 1).to_bytes(size, "little") for value in values)))
    return out


def _stubs(session: Session, artifact: str, given: list[str]) -> list[dict]:
    """A stub for each import that returns nothing, and for those `--import` gives a value. Any other one stops the run."""
    try:
        functions = session.module(artifact).imports()
    except Unread as error:
        raise ValueError(f"what the module imports could not be read: {error}") from error
    values = dict(text.partition("=")[::2] for text in given)
    out, seen = [], set()
    for module, field_name, results in functions:
        name = f"{module}.{field_name}"
        seen.add(name)
        if results and name not in values:
            continue
        parts = values.get(name, "").split(",") if results else []
        if len(parts) != len(results):
            raise ValueError(f"--import {name} needs {len(results)} values: {', '.join(results)}")
        out.append({"module": module, "field": field_name,
                    "results": [{"type": kind, "value": value.strip()} for kind, value in zip(results, parts)]})
    if set(values) - seen:
        raise ValueError(f"the module has no function import {', '.join(sorted(set(values) - seen))}")
    return out


# The run

@dataclass
class Ran:
    """One step of the run: what it chose, where its opcode stood, and the words its handler read."""

    slot: int
    position: int | None = None
    word: int = 0
    operands: list = field(default_factory=list)    # (position, word)


@dataclass
class Rerun:
    steps: list
    outcome: dict
    results: list | None
    calls: list             # of imports
    run_id: str
    whole: bool


def run(session: Session, machine: Machine, how: Reads, inputs: Inputs) -> Rerun:
    """Runs the captured module once more, offline, and reads what it chose by at each step."""
    site = machine.site
    target = {"function_index": int(inputs.call)} if (inputs.call or "").isdigit() else \
        {"export": inputs.call} if inputs.call else {"function_index": site.function}
    arguments = []
    for text in inputs.arguments:
        kind, colon, value = text.partition(":")
        if not colon:
            raise ValueError(f"--arg takes TYPE:VALUE, as i32:5, not {text}")
        arguments.append({"type": kind, "value": value})
    record = session.client.call("run_wasm_function", body={
        "artifact_id": site.artifact, "sha256": site.sha256, **target, "args": arguments,
        "imports": _stubs(session, site.artifact, inputs.imports),
        "memory_writes": [{"offset": address, "hex": data.hex()} for address, data in _written(session, inputs)],
        "limits": LIMITS, "confirm_offline_execution": True,
        "observe": {"sites": [site.offset, *how.sites],
                    "memory": [{"offset": address, "length": 4} for address in (how.counter, how.word)]}})
    if not record.get("stored", True):
        raise ValueError(f"the backend could not keep the run: {record.get('store_error')}")
    observed, data, start = record["observed"], "", 0
    while start is not None and observed["length"]:
        page = session.client.call("get_wasm_run_memory", run_id=record["run_id"], read=observed["read"], start=start, length=PAGE)
        data, start = data + page["hex"], page["next_start"]
    steps: list[Ran] = []
    waiting: list[tuple] = []
    for where, number, counter, word in struct.iter_unpack("<4I", bytes.fromhex(data)):
        if where:
            waiting.append(((counter - how.step) // how.step, word))
            continue
        # The last word that was read before a choice is the one it was made by. The others belong to the step before.
        *operands, opcode = waiting or [(None, 0)]
        if steps:
            steps[-1].operands += operands
        steps.append(Ran(number, *opcode))
        waiting = []
    if steps:
        steps[-1].operands += waiting
    return Rerun(steps, record["outcome"], record["results"], record["import_calls"], record["run_id"], observed["complete"])


def _orders(machine: Machine) -> list[list[Step]]:
    """The orders of the page that one run can be: what each thread chose. Samples are also cut where the machine stood still,
    and a run may be one of the parts or all of them."""
    lists = [run.steps for run in machine.runs]
    if machine.site.stream is None and len(lists) > 1:
        lists.append([step for steps in lists for step in steps])
    out = []
    for steps in lists:
        threads: dict = {}
        for step in steps:
            if isinstance(step, Step):
                threads.setdefault(step.thread, []).append(step)
        out += threads.values()
    return out


def compared(machine: Machine, steps: list[Ran]) -> tuple[bool | None, str]:
    """Whether the run chose what the page's own run did, None where nothing can tell, and a line about it."""
    keys = {slot: handler.key for handler in machine.handlers for slot in handler.slots}

    def alike(order: list[Step]) -> int:
        # What a choice was made with says more than the handler, which may stand in several slots.
        return next((at for at, (one, ran) in enumerate(zip(order, steps)) if
                     (one.slot != ran.slot if one.slot is not None else one.key != keys.get(ran.slot, ran.slot))), min(len(order), len(steps)))
    best = max(_orders(machine), key=lambda order: (alike(order), len(order) == len(steps)), default=[])
    says, order = ("samples say", "sampled order") if machine.site.stream is None else ("recording says", "recorded order")
    if steps and alike(best) == len(steps):
        more = f". The {order} goes on for {len(best) - len(steps)} more, so the page ran the machine longer or again" * (len(best) > len(steps))
        return True, f"it chose what the {says} at all {len(steps)} steps, so these inputs are the page's{more}"
    if not best or machine.holes:
        return None, "there is no whole order of the page to compare with, so nothing shows that these inputs are the page's"
    return False, (f"it leaves the {order} at step {alike(best) + 1} of {len(best)}: another input than the page's, one that "
                   "is missing, or not the run that this order begins with. What follows is the program all the same, as it runs "
                   "with these inputs")


def listing(machine: Machine, how: Reads, steps: list[Ran], written: int) -> tuple[list[str], list[str]]:
    """The program by position, with each word as its handler saw it, and what was never read."""
    names = {slot: handler.what for handler in machine.handlers for slot in handler.slots}
    seen: dict[int, tuple] = {}
    counts: Counter = Counter()
    onward: dict[int, list] = {}
    varies = set()
    for step, following in zip(steps, [*steps[1:], None]):
        if step.position is None:
            continue
        shown = (step.slot, tuple(step.operands))
        if step.position in seen and seen[step.position] != shown:
            varies.add(step.position)
        seen.setdefault(step.position, shown)
        counts[step.position] += 1
        beyond = max([step.position, *(position for position, _ in step.operands)]) + 1
        if following and following.position not in (None, *onward.setdefault(step.position, [])):
            onward[step.position].append(following.position if following.position != beyond else -1)
    lines, covered = [], set()
    for position in sorted(seen):
        slot, operands = seen[position]
        covered |= {position, *(place for place, _ in operands)}
        apart = [f"{word}" if place == position + 1 + at else f"[{place}] {word}" for at, (place, word) in enumerate(operands)]
        beyond = max([position, *(place for place, _ in operands)]) + 1
        ways = list(dict.fromkeys(onward.get(position, [])))
        goes = "  -> " + " or ".join(str(beyond if way == -1 else way) for way in ways) if any(way != -1 for way in ways) else ""
        lines.append(f"{position:6d}  slot {slot:4d}  {names.get(slot, '?')}  {' '.join(apart)}".rstrip() + goes
                     + f"  x{counts[position]}" + ("  (differs from visit to visit; this is the first)" if position in varies else ""))
    notes = []
    missed = sorted(set(range(written)) - covered)
    if missed:
        notes.append(f"never read, so still encrypted here: {wasmcode.ranges(missed)}")
    return lines, notes


def program_length(session: Session, how: Reads, inputs: Inputs) -> int:
    """How many words the inputs put where the machine reads its program."""
    return sum(len(data) // 4 for address, data in _written(session, inputs) if address == how.base)
