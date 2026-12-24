"""An interpreter in JavaScript: its handlers and the order in which they were chosen.

A handler is a function that the page picks from a table, or an arm of a `switch` or an if ladder. The recording
says which ran and in what order, and the script's own text says which number selects each."""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field
import re
from typing import NamedTuple

from . import machine as sites
from .dispatch import same
from .javascript import Arm, Script
from .machine import Site
from .machines import Handler, Helper, Machine, Run, Step
from .place import View
from .session import Session


def build(session: Session, site: Site, found: list[Site], limit: int, code: bool = True) -> Machine:
    """The interpreter at a site. `limit` is how many choices to read of a recording; `code` asks for the handlers' code."""
    script = session.script(site.sha256) if code and site.artifact else None
    if code and not site.artifact:
        session.miss("the handlers' code", "the script's text was not stored")
    if site.evidence:
        machine = _sampled(site, script)
    elif site.form == "call":
        machine = _called(session, site, found, limit, script)
    else:
        machine = _branched(session, site, found, limit, script)
    if script and site.position is not None:
        machine.selected = f"it chooses with `{script.around(site.position)}`"
    machine.view = View()
    return machine


def _where(script: Script | None, start: int, end: int) -> str:
    if script is None:
        return f"position {start} to {end}"
    line, column = script.place(start)
    return f"line {line} column {column}"


def _describe(handler: Handler, script: Script, start: int, end: int, known: dict, constants: set) -> str | None:
    """Fills in what the source says of a handler function, and returns the table that holds it."""
    label = script.label(start)
    handler.opcodes = [key for key in label.keys if isinstance(key, int)]
    known.update({key: handler.key for key in handler.opcodes})
    begins = script.tokens[script.header(start)[0]].start
    handler.what = f"{handler.what} {label.name}" if label.name else handler.what
    handler.what += f", {_where(script, start, end)}"
    handler.code = script.excerpt(begins, end)
    named = script.outside(start, end)
    if named:
        handler.note = "named outside it: " + ", ".join(f"{name} = {value!r}" for name, value in named.items())
    constants |= script.numbers(start, end)
    return label.table


def _functions(machine: Machine, script: Script | None, places: dict) -> None:
    """The handlers that are functions: those that ran, and those of the same table that never did.

    `places` says for each key in which script it stands and where."""
    counts, constants, tables = machine.counted(), set(), Counter()
    for key in dict.fromkeys([*places, *counts]):
        handler = Handler(key, str(key), str(key), count=counts[key])
        machine.handlers.append(handler)
        text, start, end = places.get(key) or (None, None, None)
        if start is None:
            handler.note = "one of the browser's own functions" if key == "unrecorded" else ""
        elif text is None:
            handler.what += f", {_where(None, start, end)}"
            handler.note = "" if script is None else "it stands in a script that was not stored"
        else:
            table = _describe(handler, text, start, end, machine.known, constants)
            if text is script:
                tables[table] += 1
    table = tables.most_common(1)[0] if tables else (None, 0)
    if script and table[0] and table[1] >= 2:
        ran = {start for text, start, _ in places.values() if text is script}
        for start, end in script.functions():
            if start not in ran and script.label(start).table == table[0]:
                handler = Handler(f"function at {start}", "function", f"function at {start}")
                _describe(handler, script, start, end, machine.known, constants)
                machine.handlers.append(handler)
    machine.constants = frozenset(constants)


# From a recording

class _Thread:
    """The functions of one recorded thread: where each stands. Their numbers mean nothing in another thread."""

    def __init__(self, session: Session, site: Site, script: Script | None):
        self.session, self.site, self.script, self.stream = session, site, script, site.stream
        self.rows = {row["handler"]: row["function"] for row in site.rows if row.get("function")}

    def summary(self, name: str) -> dict:
        return sites.summary(self.session, self.stream, f"what the recording says of {name}", kind="js", id=name.split(":")[1])

    def place(self, name: str, function: dict | None = None) -> tuple | None:
        """Script, start and end of a function. The script is None when its text cannot be read."""
        function = function or self.rows.get(name) or self.summary(name).get("function") or {}
        if function.get("source_start") is None:
            return None
        text = self.script
        if self.script and function["script_id"] != self.site.script_id:
            # It stands in another script, whose text only the function's own summary names.
            sha256 = ((self.summary(name).get("function") or {}).get("text_location") or {}).get("sha256") or ""
            text = self.session.script(sha256) if self.session.script_artifact(sha256) else None
        return text, function["source_start"], function["source_end"]


def _called(session: Session, site: Site, found: list[Site], limit: int, script: Script | None) -> Machine:
    runs, places, names, own, began = [], {}, {}, {}, {}
    for other in same(found, site):
        thread, here = _Thread(session, other, script), {}
        order, whole = sites.choices(session, other, limit)
        first = {handler: step for handler, _, step in reversed(order)}
        for handler in dict.fromkeys(handler for handler, *_ in order):
            place = thread.place(handler) if handler.startswith("js:") else None
            here[handler] = names.setdefault((id(place[0]), place[1]), handler) if place else handler
            if place:
                places.setdefault(here[handler], place)
                own.setdefault(here[handler], (thread, handler))
                began.setdefault(here[handler], (thread.stream, first[handler], handler))
        runs.append(Run(f"stream {thread.stream['stream']}", [Step(here[handler], depth) for handler, depth, _ in order], whole))
    chained = _chained(site, found)
    if chained:
        session.miss("part of the program", "its handlers choose the next one themselves, so each of these places holds a part of the "
                     "order: " + ", ".join(f"--function js:{one.function} --at {one.offset}" for one in [site, *chained]))
    machine = Machine(site, [], runs, holes=_incomplete(site, runs), began=began)
    _functions(machine, script, places)
    _helpers(machine, own, {(id(text), start) for text, start, _ in places.values()})
    return machine


def _chained(site: Site, found: list[Site]) -> list[Site]:
    """The other places of this machine when it has no one dispatcher: each stands in a handler and chooses among the same ones."""
    def reached(one: Site) -> set:
        return {(row["function"].get("source_start"), row["function"].get("source_end")) for row in one.rows if row.get("function")}
    handlers = reached(site)
    return [one for one in found if one.kind == "js" and one.form == "call" and one.stream and one.key != site.key
            and one.stream["stream"] == site.stream["stream"] and one.sha256 == site.sha256
            and one.source_range in handlers and len(reached(one) & handlers) > 1]


def _incomplete(site: Site, runs: list[Run]) -> str | None:
    if not all(run.whole for run in runs):
        return "the order read is not all of it; raise --steps"
    return None if site.whole else site.part or "the recording is not whole"


def _helpers(machine: Machine, own: dict, handlers: set) -> None:
    """What the handlers call and is no handler, each once, and how often each handler called it."""
    for handler in machine.handlers:
        if handler.key not in own:
            continue
        thread, number = own[handler.key]
        found, called = thread.summary(number), {}
        for callee in found.get("callees", []):
            function = callee.get("function") or {}
            if function.get("kind") != "js":
                continue
            name = f"js:{function['id']}"
            place = thread.place(name, function)
            if place is None or (id(place[0]), place[1]) in handlers:
                continue
            called[name] = callee["count"]
            if name not in machine.helpers:
                machine.helpers[name] = _helper(name, thread.script is not None, *place)
        machine.calls[handler.key] = (found.get("entered") or 1, called)
        handler.calls = list(called)


def _helper(name: str, readable: bool, script: Script | None, start: int, end: int) -> Helper:
    if script is None:
        return Helper(f"{name}, {_where(None, start, end)}", None,
                      "it stands in a script that was not stored" if readable else "")
    label = script.label(start)
    return Helper(name + (f" {label.name}" if label.name else "") + f", {_where(script, start, end)}",
                  script.excerpt(script.tokens[script.header(start)[0]].start, end))


def _branched(session: Session, site: Site, found: list[Site], limit: int, script: Script | None) -> Machine:
    rows = {row["handler"]: row for other in same(found, site) for row in other.rows}
    ways = _ways(script, site, rows) if script else _Ways()

    def key(handler: str) -> str:
        return ways.keys.get(handler, handler)
    runs = []
    for other in same(found, site):
        order, whole = sites.choices(session, other, limit)
        runs.append(Run(f"stream {other.stream['stream']}", [Step(key(handler), depth) for handler, depth, _ in order], whole))
    machine = Machine(site, [], runs, "arms", holes=_incomplete(site, runs))
    if script:
        lost: Counter = Counter()
        for key_of, count in machine.counted().items():
            lost[ways.why(key_of)] += count
        machine.unplaced = _unplaced(lost)
    _arms(machine, script, ways)
    return machine


class _After(NamedTuple):
    """Where the code goes on when no arm of the source holds the place."""

    position: int
    empty: list         # the arms that do nothing, so that their steps go on here too
    others: bool        # and so do the values that no arm takes


@dataclass
class _Ways:
    """Where the source has what each choice of one place leads to."""

    arms: list = field(default_factory=list)    # of the switch or ladder
    ran: dict = field(default_factory=dict)     # key of a handler to its arm, also one that belongs to none of `arms`
    keys: dict = field(default_factory=dict)    # what the recording calls a handler to its key
    after: dict = field(default_factory=dict)   # key to an _After
    places: dict = field(default_factory=dict)  # of a place without arms: what the recording calls a handler to where it stands
    lost: dict = field(default_factory=dict)    # what the recording calls a handler to why it could not be given to an arm

    def why(self, key: str) -> str | None:
        """Why the steps of a key belong to no arm that can be named, or None."""
        if key in self.lost or key in self.ran or key in self.after or key in self.places:
            return self.lost.get(key)
        if not key.startswith("at:"):
            return "the recording names the function that ran, not the case that called it" if self.arms else None
        return "the ranking lists only the handlers that ran most"


def _ways(script: Script, site: Site, rows: dict) -> _Ways:
    """Gives each handler of a recording to the arm that its text stands in.

    What no arm holds comes after the switch or the ladder. A step gets there when no case takes it, or through an arm
    that does nothing."""
    out = _Ways()
    own = script.choosing(site.position, site.source_range[0]) if site.position is not None else None
    # An arm that holds the choice itself is no way it can go.
    arms = [arm for arm in script.arms(*site.source_range)
            if (arm.group == own if own else site.position is None or not arm.start <= site.position < arm.end)]
    positions = {name: row.get("source_position") for name, row in rows.items() if not row.get("function")}
    chosen = {name: _smallest(arms, position) for name, position in positions.items() if position is not None}
    groups = Counter(arm.group for arm in chosen.values() if arm and arm.group)
    group = own or (groups.most_common(1)[0][0] if groups else None)
    out.arms = [arm for arm in arms if group and arm.group == group]
    empty = [arm for arm in out.arms if arm.empty]
    last = max((arm.start for arm in out.arms), default=0)
    # A `default`, or the last `else` of a ladder, takes every other value. One that does nothing sends it on.
    others = not any(arm.rest for arm in out.arms) and \
        not any(arm.beside == group and arm.start > last and not arm.empty for arm in arms if group)
    for name, position in positions.items():
        arm = chosen.get(name)
        if arm is None and position is not None and len(empty) == 1 and not others:
            arm = empty[0]
        if arm:
            out.keys[name] = f"arm at {arm.start}"
            out.ran[out.keys[name]] = arm
        elif position is None:
            out.lost[name] = rows[name].get("source_unavailable") or "the recording does not say where they go on"
        elif not out.arms:
            out.places[name] = position
        elif empty or others:
            out.keys[name] = f"after at {position}"
            out.after[out.keys[name]] = _After(position, empty, others)
        else:
            out.lost[name] = "they go on where no case or branch of the source stands"
    return out


def _unplaced(lost: Counter) -> str | None:
    """How many choices no arm could be named for, from how many there are for each reason."""
    del lost[None]
    return f"{lost.total()} choices could not be given to a case: {'; '.join(sorted(lost))}" if lost else None


def _smallest(arms: list[Arm], position: int) -> Arm | None:
    return min((arm for arm in arms if arm.start <= position < arm.end), key=lambda arm: arm.end - arm.start, default=None)


def _arms(machine: Machine, script: Script | None, ways: _Ways) -> None:
    """The handlers that are arms: those that ran, and the others of the same switch or ladder."""
    counts, constants = machine.counted(), set()
    listed = {f"arm at {arm.start}": arm for arm in ways.arms}
    # An empty arm has no code of its own: its steps are counted where they go on.
    gone = {f"arm at {arm.start}" for key, after in ways.after.items() if counts[key] for arm in after.empty}
    unit = "case" if any(arm.group.startswith("switch at ") for arm in ways.arms) else "branch"
    readable = not any(arm.unread for arm in ways.arms)
    for key in dict.fromkeys([*listed, *counts]):
        if key in gone:
            continue
        arm = listed.get(key) or ways.ran.get(key)
        handler = Handler(key, str(key), str(key), count=counts[key])
        machine.handlers.append(handler)
        if key in ways.after:
            _goes_on(machine, handler, script, unit, ways.after[key])
            if ways.after[key].others and unit == "case" and readable and len(ways.after) == 1:
                machine.rest = key
            continue
        if not arm:
            place = ways.places.get(key)
            handler.what += f", {_where(script, place, place)}" if place is not None else ""
            handler.note = "no case or branch of the source holds this place" if script and str(key).startswith("at:") else ""
            continue
        line, column = script.place(arm.start)
        handler.title = handler.what = f"`{arm.test if len(arm.test) <= 80 else arm.test[:80] + '...'}`, line {line} column {column}"
        handler.opcodes, handler.others = [value for value in arm.keys if isinstance(value, int)], arm.rest
        machine.known.update({value: key for value in handler.opcodes})
        if arm.rest and readable:
            machine.rest = key
        handler.code = script.excerpt(arm.start, arm.end)
        named = script.outside(arm.start, arm.end)
        if named:
            handler.note = "named outside it: " + ", ".join(f"{name} = {value!r}" for name, value in named.items())
        constants |= script.numbers(arm.start, arm.end)
    machine.constants = frozenset(constants)


def _goes_on(machine: Machine, handler: Handler, script: Script, unit: str, after: _After) -> None:
    """Describes the steps that run no arm: they go on after the switch or the ladder."""
    names = [f"`{arm.test}`" for arm in after.empty]
    handler.title = handler.what = " or ".join([*names, *[f"no {unit}"] * after.others]) + f", {_where(script, after.position, after.position)}"
    handler.opcodes, handler.others = [value for arm in after.empty for value in arm.keys if isinstance(value, int)], after.others
    machine.known.update({value: handler.key for value in handler.opcodes})
    ways = [f"no {unit} takes the value"] * after.others + [f"{name} does, which does nothing" for name in names]
    handler.note = f"the code goes on here when {' or '.join(ways)}" + ("; the recording does not tell them apart" if len(ways) > 1 else "")


# From armed sites

def _sampled(site: Site, script: Script | None) -> Machine:
    armed = site.evidence
    threads: dict[tuple, list] = defaultdict(list)
    places, by_place, known = {}, {}, {}
    ladder = armed.shape in ("switch", "if ladder")
    arms = _ladder(script, armed) if script and ladder else []
    by_number = {value: arm for arm in arms for value in arm.keys}
    rest = next((arm for arm in arms if arm.rest), None)
    lost: Counter = Counter()       # why a step's arm is not known

    def key(step) -> object:
        if step.handler:
            name = by_place.setdefault(step.handler, f"function at {step.handler[0]}")
            places[name] = (script, *step.handler)
            known[step.key] = name
            return name
        arm = by_number.get(step.key)
        if arm is None and (other := _other(arms, step.key)):
            lost[other] += 1
            return step.key
        arm = arm or rest
        return f"arm at {arm.start}" if arm else step.key
    for step in armed.steps:
        threads[step.thread].append(Step(key(step), step.depth, step.key))
    runs = [Run(f"thread {thread[2]} of process {thread[1]}", steps, armed.holes is None) for thread, steps in threads.items()]
    machine = Machine(site, [], runs, "arms" if ladder else "handler functions", holes=armed.holes)
    if ladder:
        _arms(machine, script, _Ways(arms))
        machine.unplaced = _unplaced(lost)
        for handler in machine.handlers:
            if isinstance(handler.key, int):
                handler.opcodes, handler.note = [handler.key], "the source names no arm for this number"
                machine.known[handler.key] = handler.key
        return machine
    _functions(machine, script, places)
    for number, name in known.items():
        if isinstance(number, int):
            machine.known[number] = name
            handler = machine.handler(name)
            handler.opcodes = sorted({*handler.opcodes, number})
    return machine


def _other(arms: list[Arm], key: object) -> str | None:
    """Why a value that no arm names may still belong to one, so that it cannot be given to the `default`."""
    unread = [label for arm in arms for label in arm.unread]
    if unread:
        return f"the source does not say what `{'`, `'.join(unread[:3])}` stands for" + (f" and {len(unread) - 3} more" if unread[3:] else "")
    kinds = {"string": lambda arm: any(isinstance(value, str) for value in arm.keys), "bigint": lambda arm: re.search(r"\dn\b", arm.test),
             "number": lambda arm: any(isinstance(value, float) for value in arm.keys)}
    if key in kinds and any(map(kinds[key], arms)):
        return f"a sample says that the value was a {key}, not which"
    return None


def _ladder(script: Script, armed) -> list[Arm]:
    """The arms of the armed switch, or of the ladder whose first test stands at the anchor."""
    inside = min(((start, end) for start, end in script.functions() if start < armed.anchor < end),
                 key=lambda one: one[1] - one[0], default=(0, len(script.text)))
    arms, at = script.arms(*inside), script.at(armed.anchor)
    if armed.shape == "switch":
        group = f"switch at {script.closes.get(at + 1, -2) + 1}"
    else:
        first = min((arm for arm in arms if arm.group and arm.start > armed.anchor), key=lambda arm: arm.start, default=None)
        group = first.group if first else ""
    return [arm for arm in arms if group and arm.group == group]
