"""An interpreter in Wasm: its handlers and the order in which they were chosen.

A handler is a function in a slot of the table a `call_indirect` goes through, or an arm of a `br_table`: a piece
of the interpreter's own code."""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field

from . import wasmcode
from .machine import RUN_GAP_NS, Site, choices, outcomes
from .machines import Handler, Helper, Machine, Run, Step
from .mcp import Refused, omitted
from .place import View
from .session import Session
from .wasmbytes import Unread


@dataclass
class Sampled:
    """What the samples of one dispatcher hold. `lines` is `(slot, function, how)` in order, and text between them
    where choices are missing."""

    lines: list = field(default_factory=list)
    lost: int = 0                                   # took a sample index, and no record arrived
    refused: int = 0                                # ran and were not kept
    gaps: Counter = field(default_factory=Counter)  # named reasons the sampler gave
    restarted: bool = False                         # one renderer used a sample number twice
    threads: list = field(default_factory=list)     # of each choice, in order
    times: list = field(default_factory=list)       # and when it was

    def holes(self, site: Site) -> str | None:
        """Why these are not all the choices, or None."""
        parts = [f"{self.lost} samples lost"] if self.lost else []
        parts += [f"{self.refused} executions refused"] if self.refused else []
        parts += [f"gap {reason} x{count}" for reason, count in self.gaps.items()]
        if self.restarted:
            parts += ["the sampler started its numbering again, so a lost sample may not show"]
        if not parts and not site.whole:
            parts = ["the session summary names a sampling gap, or could not be read"]
        return "; ".join(parts) or None


def _window(event: dict) -> tuple:
    """The sampling window of a count of refused executions."""
    return event["session_id"], event["process_id"], event["monotonic_time_ns"]


def samples(session: Session, site: Site) -> Sampled:
    """One dispatcher's samples in record order. A `br_table` sample names the slot only."""
    stream = "indirect" if site.indirect else "dispatch"
    events = session.pages("the dispatch order", "get_events", "events",
                           type=f"wasm_{stream}_observation,wasm_{stream}_overflow,gap")
    digests = {artifact["artifact_id"]: artifact["sha256"] for artifact in session.artifacts("wasm")}
    events.sort(key=lambda event: (event["session_id"], event["process_id"], int(event["sequence_number"])))
    seen: dict[tuple, list[int]] = defaultdict(list)
    # A window's count of refused executions can be written more than once. All of them carry the time that opened
    # it, and the largest is the count (protocol/native-wasm-dispatch-v1.md, "Overflow identities").
    windows: Counter = Counter()
    for event in events:
        overflow = event.get("wasm_overflow") or {}
        if overflow.get("kind") == "omitted":
            windows[_window(event)] = max(windows[_window(event)], overflow["omitted_count"])
        sample = event.get("wasm_observation") or {}
        if sample.get("status") == "decoded":
            seen[event["session_id"], event["process_id"]].append(sample["sample_index"])
    # The sampler numbers every record it takes, so a number that never arrived is a lost one.
    missing = {key: sorted(set(range(max(indices) + 1)) - set(indices)) for key, indices in seen.items()}
    out = Sampled(lost=sum(map(len, missing.values())),
                  restarted=any(len(set(indices)) < len(indices) for indices in seen.values()))
    renderer = None
    for event in events:
        key = (event["session_id"], event["process_id"])
        if event["type"] == "gap":
            data = event["payload"]
            # Below content access a record does not name its reason. The session summary does, so an unnamed gap
            # counts here when that names one of this sampler.
            reason = bytes.fromhex(data).decode("utf-8", "replace") if not omitted(data) else \
                "" if site.whole else f"native_wasm_{stream}, reason withheld"
            if reason.startswith(f"native_wasm_{stream}"):
                out.gaps[reason] += 1
                out.lines.append(f"GAP: {reason}")
            continue
        overflow = event.get("wasm_overflow")
        if overflow is not None:
            if overflow.get("kind") == "omitted":
                if refused := windows.pop(_window(event), 0):
                    out.refused += refused
                    out.lines.append(f"GAP: {refused} executions refused in one window")
            elif (overflow.get("function_index"), overflow.get("module_byte_offset")) == (site.function, site.offset):
                out.refused += 1
                out.lines.append(f"GAP: one execution refused, slot {overflow.get('slot', overflow.get('selector'))}")
            continue
        sample = event.get("wasm_observation") or {}
        if sample.get("status") != "decoded":
            continue
        earlier = [index for index in missing[key] if index < sample["sample_index"]]
        if earlier:
            out.lines.append(f"GAP: {len(earlier)} samples lost")
            missing[key] = missing[key][len(earlier):]
        if (digests.get(event["artifact_id"]), sample["function_index"], sample["module_byte_offset"]) != \
                (site.sha256, site.function, site.offset):
            continue
        if renderer not in (None, key):
            out.lines.append(f"another renderer: session {key[0]}, process {key[1]}")
        renderer = key
        out.threads.append(event.get("thread_id"))
        out.times.append(int(event["monotonic_time_ns"]))
        if site.indirect:
            function = sample["callee_function_index"] if sample["resolution"] == "resolved" else None
            out.lines.append((sample["slot"], function, sample["resolution"]))
        else:
            out.lines.append((sample["selector"], None, "arm"))
    return out


def _table(tables: dict, functions: set[int]) -> dict[int, int | None]:
    """A recording names functions, not a table: the one that holds most of them, or none."""
    best = max(tables.values(), key=lambda table: len(set(table.values()) & functions), default={})
    return dict(best) if set(best.values()) & functions else {}


def same(found: list[Site], site: Site) -> list[Site]:
    """This dispatcher in every recorded thread."""
    return [other for other in found if other.stream and other.key == site.key]


def _index(handler: str) -> int:
    return int(handler.rsplit(":", 1)[1])


def _text(session: Session, artifact: str, functions: list[int], what: str) -> dict[int, tuple[str | None, str, list[int]]]:
    """The code of functions, each with why there is none, and what it calls."""
    out: dict[int, tuple[str | None, str, list[int]]] = {}
    for function in functions:
        try:
            rows = session.read_code(artifact, function)
        except Refused as error:
            out[function] = None, session.why(error), []
            continue
        out[function] = ("\n".join(row.text for row in rows), "", wasmcode.called(rows)) if rows is not None else (None, "", [])
    if any(code is None and not why for code, why, _ in out.values()):
        session.miss(f"the code of {what}", "this permission level omits captured content")
    failed = sum(1 for code, why, _ in out.values() if code is None and why)
    if failed:
        session.miss(f"the code of {failed} {what.removeprefix('the ')}", "the file says why at each")
    return out


def _helpers(session: Session, site: Site, machine: Machine, own: set[int], shared: set[int] = frozenset()) -> None:
    """What the handlers call and is no handler, each once. `shared` is what the code calls that they go on in."""
    for handler in machine.handlers:
        handler.calls = [function for function in handler.calls if function not in own]
    named, imported = session.names(site.artifact), session.functions(site.artifact).imported
    wanted = sorted({function for handler in machine.handlers for function in handler.calls} | shared - own)
    read = _text(session, site.artifact, [function for function in wanted if function >= imported], "the helper functions")
    for function in wanted:
        code, why, _ = read.get(function, ("(imported: the page runs it, not the module)", "", []))
        machine.helpers[function] = Helper(f"f{function}" + (f" {named[function]}" if function in named else ""), code, why)


def build(session: Session, site: Site, found: list[Site], limit: int, code: bool = True) -> Machine:
    """The interpreter at a site. `limit` is how many choices to read of a recording; `code` asks for the handlers' code."""
    if not site.artifact:
        code = False
        session.miss("the code of the handlers", "the module was not stored")
    if site.indirect or site.stream and (site.form == "call" or any(key.startswith("wasm:") for key in site.counts)):
        return _table_machine(session, site, found, limit, code)
    return _arm_machine(session, site, found, limit, code)


def _incomplete(site: Site, runs: list[Run]) -> str | None:
    if not all(run.whole for run in runs):
        return "the order read is not all of it; raise --steps"
    return None if site.whole else "the recording is not whole"


def _sampled_runs(site: Site, sampled: Sampled, key) -> list[Run]:
    """The samples in order, cut where the machine stood still, with the thread of each when there are several."""
    mixed, whole = len(set(sampled.threads)) > 1, sampled.holes(site) is None
    runs, choice, before = [Run("", [], whole)], zip(sampled.threads, sampled.times), None
    if mixed:
        runs[0].steps.append(f"{len(set(sampled.threads))} threads are mixed here; the last column says which")
    for line in sampled.lines:
        if isinstance(line, str):
            runs[-1].steps.append(line)
            continue
        thread, time = next(choice)
        if before is not None and time - before > RUN_GAP_NS:
            runs.append(Run("", [], whole))
        before = time
        runs[-1].steps.append(Step(key(*line), 0, line[0], thread if mixed else None))
    for number, run in enumerate(runs, 1):
        run.title = f"run {number}, more than a second after the one before" if number > 1 else ""
    return runs


# Functions in a table

def _table_machine(session: Session, site: Site, found: list[Site], limit: int, code: bool) -> Machine:
    tables, unplaced = session.elements(site.artifact) if site.artifact else ({}, 0)
    names = session.names(site.artifact) if site.artifact else {}
    by_slot: Counter = Counter()
    observed: dict[int, set] = defaultdict(set)     # slot to what a sample saw it call, None for nothing
    if site.stream is None:
        sampled = samples(session, site)
        for line in sampled.lines:
            if not isinstance(line, str):
                by_slot[line[0]] += 1
                observed[line[0]].add(line[1])
        runs = _sampled_runs(site, sampled, lambda slot, function, how: how if function is None else function)
        holes, slots = sampled.holes(site), dict(tables.get(site.table, {}))
    else:
        runs = []
        for other in same(found, site):
            order, whole = choices(session, other, limit)
            runs.append(Run(f"stream {other.stream['stream']}", [
                Step(_index(key) if key.startswith("wasm:") else key, depth) for key, depth, _ in order], whole))
        holes = _incomplete(site, runs)
        slots = _table(tables, {step.key for run in runs for step in run.steps if isinstance(step.key, int)})
    machine = Machine(site, [], runs, holes=holes)
    counts = machine.counted()
    at: dict[int | None, set] = defaultdict(set)
    for slot, function in slots.items():
        at[function].add(slot)
    for slot, seen in observed.items():
        for function in seen:           # the table may have changed after the module filled it
            at[function].add(slot)
    for function in counts:
        if isinstance(function, int):
            at.setdefault(function, set())
    machine.empty = sorted(at.pop(None, set()) - {slot for held in at.values() for slot in held})
    machine.chosen_empty = sum(by_slot[slot] for slot in machine.empty)
    for function in sorted(at, key=lambda function: (min(at[function], default=1 << 32), function)):
        held = sorted(at[function])
        title = f"f{function}, slot {'/'.join(map(str, held)) or '?'}"
        machine.handlers.append(Handler(function, f"f{function}" + (f" {names[function]}" if function in names else ""),
                                        title, held, count=counts[function], split={slot: by_slot[slot] for slot in held}
                                        if len(held) > 1 and by_slot else {}))
    if unplaced:
        session.miss(f"{unplaced} table items", "their slot cannot be read from the module's bytes")
    if code:
        for function, (text, why, called) in _text(session, site.artifact, list(at), "the handlers").items():
            handler = machine.handler(function)
            handler.code, handler.note, handler.calls = text, why, called
        _helpers(session, site, machine, set(at))
    rows = session.read_code(site.artifact, site.function) if code else None
    if rows:
        by_function = {slot: handler.key for handler in machine.handlers for slot in handler.slots}
        bits = wasmcode.opcode_field(rows, site.offset, set(by_function), wasmcode.Memory(session, site.artifact))
        _number(machine, bits, by_function)
        text = wasmcode.choice(rows, site.offset)[1]
        machine.selected = f"the slot is `{text}`" if text else ""
    else:
        machine.view = None
    return machine


def _number(machine: Machine, bits: wasmcode.Field | str, handlers: dict) -> None:
    """How the program's number is read, and which handler each number selects."""
    machine.view = None
    if isinstance(bits, str):
        machine.unread = bits
        return
    machine.known = {number: handlers[slot] for number, slot in bits.slots.items() if slot in handlers}
    whole = bits.mask == (1 << 8 * bits.width) - 1
    if bits.shift == 0 and (whole or bits.mask < 256):
        # A whole number is one unit of the program. A few low bits of a word are the low bits of its first byte.
        machine.words = bits.width if whole else 1
        machine.view = View() if whole else View(bits.mask, bits.width)
    else:
        machine.unread = f"the program's number stands in the middle of a {bits.width}-byte word"
    for handler in machine.handlers:
        handler.opcodes = sorted(number for number, key in machine.known.items() if key == handler.key)


# Arms of a br_table

def _arm_machine(session: Session, site: Site, found: list[Site], limit: int, code: bool) -> Machine:
    rows = session.code(site.artifact, site.function) if code else None
    switch, why = None, f"the readable code of function {site.function} shows none at byte {site.offset}"
    try:
        switch = wasmcode.switch(rows, site.offset, session.module(site.artifact)) if rows else None
    except Unread as error:
        why = str(error)
    if rows and not switch:
        session.miss("the arms of the br_table", why)
    arms = {slot: arm for arm in (switch.arms if switch else []) for slot in arm.slots}

    def key(slot: int) -> object:
        arm = arms.get(slot, arms.get(wasmcode.DEFAULT))
        return f"at:{arm.piece.at}" if arm and arm.piece else arm.leaves if arm else slot
    if site.stream is None:
        sampled = samples(session, site)
        runs, holes = _sampled_runs(site, sampled, lambda slot, *_: key(slot)), sampled.holes(site)
    else:
        runs = []
        for other in same(found, site):
            order, whole = outcomes(session, other, limit)
            runs.append(Run(f"stream {other.stream['stream']}", [Step(key(slot), depth, slot) for slot, depth in order], whole))
        holes = _incomplete(site, runs)
    machine = Machine(site, [], runs, "arms", holes=holes)
    given = Counter(step.slot for run in runs for step in run.steps if isinstance(step, Step))
    if not switch:
        machine.unit, machine.view = "slots", None
        machine.handlers = [Handler(slot, "its code was not read", f"slot {slot}", [slot], count=count)
                            for slot, count in sorted(given.items())]
        return machine
    bits = wasmcode.opcode_field(rows, site.offset, set(arms) - {wasmcode.DEFAULT}, wasmcode.Memory(session, site.artifact))
    names = session.names(site.artifact)
    for arm in switch.arms:
        slots = [slot for slot in arm.slots if slot != wasmcode.DEFAULT]
        own = [f"slot {wasmcode.ranges(slots)}"] if slots else []
        own += ["any other slot"] if wasmcode.DEFAULT in arm.slots else []
        count = sum(times for slot, times in given.items() if arms.get(slot, arms.get(wasmcode.DEFAULT)) is arm)
        name = key(arm.slots[0])
        if arm.piece:
            called = [f"f{one}" + (f" {names[one]}" if one in names else "") for one in arm.piece.calls]
            what = f"code at {arm.piece.at} to {arm.piece.end}" + (f", calls {', '.join(called)}" if called else "")
        else:
            what = f"`{arm.leaves}`"
        machine.handlers.append(Handler(name, what, " or ".join(own), slots, count=count, code=arm.piece.text if arm.piece else "",
                                        calls=arm.piece.calls if arm.piece else [],
                                        split={slot: given[slot] for slot in slots} if len(slots) > 1 else {}))
    _number(machine, bits, {slot: key(slot) for slot in [*arms, wasmcode.DEFAULT] if slot in arms})
    machine.selected = f"the br_table is given `{switch.tested}`"
    if isinstance(bits, wasmcode.Field):
        where = "the loaded number" if bits.mask >= 1 << 16 else \
            f"bits {bits.shift} to {bits.shift + bits.mask.bit_length() - 1} of the {bits.width}-byte word" if bits.width > 1 else "one byte"
        machine.selected += f"; the program's number is {where}" + (
            ", looked up in a table of the module's data" if bits.table else "")
        for handler in machine.handlers:
            fields = wasmcode.operands(handler.code or "", bits.names)
            if fields and bits.width > 1:
                machine.fields[handler.key] = fields
    for label, piece in sorted(switch.shared.items()):
        users = [handler.title for handler, arm in zip(machine.handlers, switch.arms) if arm.piece and label in arm.piece.next]
        machine.shared.append((f"L{label}, code at {piece.at} to {piece.end}, where "
                               + (", ".join(users) if users else "other shared code") + " can go on", piece.text))
    _helpers(session, site, machine, set(), {function for piece in switch.shared.values() for function in piece.calls})
    return machine
