"""An interpreter in JavaScript: its handlers and the order in which they were chosen.

A handler is a function that the page picks from a table, or an arm of a `switch` or an if ladder. The recording
says which ran and in what order, and the script's own text says which number selects each."""

from __future__ import annotations

from collections import Counter, defaultdict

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
    return None if site.whole else "the recording is not whole"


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
    positions = {row["handler"]: row.get("source_position") for other in same(found, site) for row in other.rows}
    arms = script.arms(*site.source_range) if script else []
    chosen = {handler: _smallest(arms, position) for handler, position in positions.items() if position is not None}

    def key(handler: str) -> str:
        arm = chosen.get(handler)
        return f"arm at {arm.start}" if arm else handler
    runs = []
    for other in same(found, site):
        order, whole = sites.choices(session, other, limit)
        runs.append(Run(f"stream {other.stream['stream']}", [Step(key(handler), depth) for handler, depth, _ in order], whole))
    machine = Machine(site, [], runs, "arms", holes=_incomplete(site, runs))
    _arms(machine, script, arms, {key(handler): arm for handler, arm in chosen.items()})
    return machine


def _smallest(arms: list[Arm], position: int) -> Arm | None:
    return min((arm for arm in arms if arm.start <= position < arm.end), key=lambda arm: arm.end - arm.start, default=None)


def _arms(machine: Machine, script: Script | None, arms: list[Arm], ran: dict) -> None:
    """The handlers that are arms: those that ran, and the others of the same switch or ladder."""
    counts, constants = machine.counted(), set()
    groups = Counter(arm.group for arm in ran.values() if arm and arm.group)
    group = groups.most_common(1)[0][0] if groups else None
    listed = {f"arm at {arm.start}": arm for arm in arms if group and arm.group == group}
    for key in dict.fromkeys([*listed, *counts]):
        arm = listed.get(key) or ran.get(key)
        handler = Handler(key, str(key), str(key), count=counts[key])
        machine.handlers.append(handler)
        if not arm:
            handler.note = "no case or branch of the source holds this place"
            continue
        line, column = script.place(arm.start)
        handler.title = handler.what = f"`{arm.test if len(arm.test) <= 80 else arm.test[:80] + '...'}`, line {line} column {column}"
        handler.opcodes = [value for value in arm.keys if isinstance(value, int)]
        machine.known.update({value: key for value in handler.opcodes})
        if arm.test.split(", ")[-1] == "default":
            machine.rest = key
        handler.code = script.excerpt(arm.start, arm.end)
        named = script.outside(arm.start, arm.end)
        if named:
            handler.note = "named outside it: " + ", ".join(f"{name} = {value!r}" for name, value in named.items())
        constants |= script.numbers(arm.start, arm.end)
    machine.constants = frozenset(constants)


# From armed sites

def _sampled(site: Site, script: Script | None) -> Machine:
    armed = site.evidence
    threads: dict[tuple, list] = defaultdict(list)
    places, by_place, known = {}, {}, {}
    ladder = armed.shape in ("switch", "if ladder")
    arms = _ladder(script, armed) if script and ladder else []
    by_number = {value: arm for arm in arms for value in arm.keys}
    rest = next((arm for arm in arms if not arm.keys), None)

    def key(step) -> object:
        if step.handler:
            name = by_place.setdefault(step.handler, f"function at {step.handler[0]}")
            places[name] = (script, *step.handler)
            known[step.key] = name
            return name
        arm = by_number.get(step.key, rest)
        return f"arm at {arm.start}" if arm else step.key
    for step in armed.steps:
        threads[step.thread].append(Step(key(step), step.depth, step.key))
    runs = [Run(f"thread {thread[2]} of process {thread[1]}", steps, armed.holes is None) for thread, steps in threads.items()]
    machine = Machine(site, [], runs, "arms" if ladder else "handler functions", holes=armed.holes)
    if ladder:
        _arms(machine, script, arms, {f"arm at {arm.start}": arm for arm in arms})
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
