"""The roles of `docs/development/agent-swarm-playbook.md` as scripts, run on the owned machine.

A lead surveys, workers claim and describe handlers, a reviewer tests each claim
against the module and the recording, and the lead carries the result to the
next build. Every role is its own `reb-api mcp` connection with the permission
its step needs, and the roles meet only in the annotation store.

The workers are not models. They read the readable code with a small parser, and
on purpose make the mistakes in `FAULTS`, once each, so a run shows whether the
review finds them. A run says nothing about how well a model reads code; it says
whether the steps and the operations hold together.

A name is written by the reviewer only. A worker's proposed name is a line of its
note, so one compare covers name and description, and no name that nobody tested
is ever shown in readable code.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass, field
import hashlib
import random
import re
import struct
import threading
import time

from . import owned_vm
from .backend import Backend
from .reading import Reader, State, Unclear, Undefined, name_for, predict
from vmre_kit.mcp import McpError, Refused, following

LEAD = ("--permission", "auto")
WORKER = ("--allow-effects", "--allow-content")
KEYS = ("status", "name", "does", "machine", "handlers", "evidence", "observed", "by", "review", "carried")
BATCH = 3
SPARE = 0xC000         # where the reviewer puts its own test program and stack in the offline memory
POLL = 0.05
# A claim this old, in seconds, is given back. A script describes a batch in far less; a model needs minutes,
# and the playbook says so.
CLAIM_STALE = 2.0

DISPATCHES = "reads the word at pc, steps over it and calls that table entry"
SPOTS = r"session \d+ artifact \d+ bytes \d+-\d+"
# The numbers a signed and an unsigned operation, or two operations that look alike, treat differently.
EDGES = [(1 << 31, 3), (3, 1 << 31), (0xFFFFFFFF, 1), (1, 0xFFFFFFFF), (1 << 31, 0xFFFFFFFF), (0x7FFFFFFF, 1 << 31),
         (0xFFFFFFFF, 1 << 31), (0xFFFFFFFB, 2), (2, 0xFFFFFFFB), (0, 0x7FFFFFFF)]


@dataclass(frozen=True)
class Fault:
    """A mistake a worker makes on purpose: its kind, and the word of the review that has to answer it."""

    kind: str
    check: str | None = None      # None: the store or the lead has to deal with it
    fits: Callable[[str, bool], bool] = lambda does, ran: ran     # which functions allow it
    spoil: Callable[[dict], None] | None = None


def _edit(key: str, pattern: str, new: str) -> Callable[[dict], None]:
    def apply(note: dict) -> None:
        note[key] = re.sub(pattern, new, note[key], count=1)
    return apply


BYTES = "16 00 00 00 28 00 00 00"
FAULTS = {
    "memory write left out": Fault("undisclosed write", "run", lambda does, ran: ran and "; mem[k" in does,
                                   _edit("does", r"; mem\[k.*", "")),
    "unsigned called signed": Fault("signedness", "run", lambda does, ran: ran and bool(re.search(r" (/|<|>)u ", does)),
                                    _edit("does", r" (/|<|>)u ", r" \1 ")),
    "signed called unsigned": Fault("signedness", "run", lambda does, ran: ran and bool(re.search(r" (/|<) ", does)),
                                    _edit("does", r" (/|<) ", r" \1u ")),
    "signed shift called unsigned": Fault("signedness", "run", lambda does, ran: ran and " >> " in does,
                                          _edit("does", " >> ", " >>> ")),
    "swapped operands": Fault("wrong effect", "run", lambda does, ran: ran and "(s2 - s1)" in does,
                              _edit("does", r"s2 - s1", "s1 - s2")),
    "wrong operand count": Fault("wrong effect", "run", lambda does, ran: ran and does.startswith("words 1; "),
                                 _edit("does", "words 1", "words 2")),
    "wrong byte range": Fault("wrong citation", "citation", spoil=_edit("evidence", r"-(\d+)$", r"-9\1")),
    "name of another effect": Fault("wrong name", "name", lambda does, ran: ran and does == "pop 2; push (s2 ^ s1)",
                                    _edit("name", ".*", "op_and")),
    "name that says too much": Fault("wrong name", "name", lambda does, ran: ran and does == "pop 2; push (s2 * s1)",
                                     _edit("name", ".*", "op_mul_key_schedule")),
    "count for a handler that never ran": Fault("false observation", "observation", lambda does, ran: not ran,
                                                _edit("observed", ".*", "stream 1 handler x12")),
    "never chosen, though it ran": Fault("false observation", "observation",
                                         spoil=_edit("observed", ".*", "never chosen in the recording")),
    "a count in other words": Fault("false observation", "observation",
                                    spoil=_edit("observed", ".*", "the recording chose it 999999 times")),
    "bytes on a line of their own": Fault("pasted bytes", "format",
                                          spoil=lambda note: note.update({"": f"the program starts {BYTES}"})),
    "bytes after the count": Fault("pasted bytes", "observation", spoil=_edit("observed", "$", f"; starts {BYTES}")),
    "bytes after the author": Fault("pasted bytes", "format", spoil=_edit("by", "$", f", program {BYTES}")),
    "pasted credential": Fault("pasted credential"),              # the store refuses it
    "worker dies with a claim": Fault("lost worker"),              # the lead gives the claim back
    "worker returns after its claim was given away": Fault("lost-claim race"),     # the store refuses the late note
}


@dataclass
class Module:
    """What the lead's brief tells every role about one build."""

    artifact: str
    sha256: str
    session: str
    ranges: dict[int, tuple[int, int]]
    dispatcher: int | None = None
    site: dict | None = None                    # get_recording_dispatchers arguments of the dispatcher
    observed: dict[int, int] = field(default_factory=dict)
    helpers: dict[int, int] = field(default_factory=dict)       # function -> times entered


def observation(module: Module, function: int) -> str:
    """The one line that is true about this function and the recording."""
    if module.site is None:
        return "not recorded in this build"
    stream = module.site["stream"]
    if function in module.observed:
        return f"stream {stream} handler x{module.observed[function]}"
    if function in module.helpers:
        return f"stream {stream} entered x{module.helpers[function]}"
    return "never chosen in the recording"


class Board:
    """Counts of what happened, and the faults still to be made. The roles share nothing else."""

    def __init__(self, faults: list[str]):
        self.lock = threading.Lock()
        self.faults, self.calls = list(faults), Counter()
        self.events: Counter = Counter()
        self.rejected: list[dict] = []
        self.made: dict[str, int | None] = {}      # fault -> the function it was planted on
        self.died: list[str] = []                  # for the score only: the lead is not told
        self.released: set[str] = set()            # workers whose old claims the lead gave back
        self.partial: list[str] = []      # what the session could not say
        self.problems: list[str] = []     # what stops a role

    def take(self, fault: str, function: int | None = None) -> bool:
        """True once for each fault of the run."""
        with self.lock:
            if fault not in self.faults:
                return False
            self.faults.remove(fault)
            self.made[fault] = function
            return True

    def plant(self, does: str, ran: bool, function: int) -> str | None:
        """The next fault this function allows. Its notes get one wrong line at most.

        A claim that was lost here does not count: the function may be the only one that a fault fits."""
        with self.lock:
            spoiled = {at for name, at in self.made.items() if FAULTS[name].spoil}
            fault = None if function in spoiled else next(
                (name for name in self.faults if FAULTS[name].spoil and FAULTS[name].fits(does, ran)), None)
            if fault:
                self.faults.remove(fault)
                self.made[fault] = function
            return fault

    def count(self, event: str, number: int = 1) -> None:
        with self.lock:
            self.events[event] += number


def parse(comment: str | None) -> dict[str, str]:
    """A note's lines by key. A line without one of `KEYS` is under the empty key."""
    out = {}
    for line in (comment or "").split("\n"):
        key, separator, value = line.partition(": ")
        out[key if separator and key in KEYS else ""] = value if separator and key in KEYS else line
    return out


def compose(note: dict[str, str]) -> str:
    return "\n".join(f"{key}: {note[key]}" if key else note[key] for key in (*KEYS, "") if note.get(key))


class Role:
    """One agent: its connection, its name, and the calls every role makes."""

    def __init__(self, backend: Backend, board: Board, name: str, flags: tuple[str, ...]):
        self.board, self.name, self.client = board, name, backend.client(*flags)

    def __enter__(self):
        return self

    def __exit__(self, *_) -> None:
        self.client.close()

    def call(self, tool: str, **arguments) -> dict:
        with self.board.lock:
            self.board.calls[tool] += 1
        return self.client.call(tool, **arguments)

    def rows(self, tool: str, key: str, **arguments) -> list:
        """Every row of a list, a page at a time."""
        rows = []
        while arguments is not None:
            page = self.call(tool, **arguments)
            rows += page[key]
            arguments = following(page)
        return rows

    def bodies(self, artifact: str) -> dict[int, tuple[int, int]]:
        """Where each function of a module starts and ends in its bytes."""
        return {index: (start, end)
                for index, start, end, _ in self.rows("get_wasm_functions", "functions", artifact_id=artifact)}

    def notes(self, module: Module, which: str = "annotated") -> dict[int, dict]:
        rows, after = {}, {}
        while True:
            # By digest the store answers alone. By artifact it reads the module too, for byte ranges not needed here.
            page = self.call("get_wasm_annotations", sha256=module.sha256, filter=which, limit=1000, **after)
            rows.update({row["function"]: row for row in page["rows"]})
            if page["next_after"] is None:
                return rows
            after = {"after": page["next_after"]}

    def counts(self, module: Module) -> tuple[dict[int, int], dict[int, int]]:
        """How often the recording chose each handler, and entered each other function but the dispatcher."""
        ranking = self.call("get_recording_dispatchers", stream=module.site["stream"])
        row = next(row for row in ranking["dispatchers"] if row["function"]["function"] == module.dispatcher
                   and row["function"]["module_sha256"] == module.sha256)
        observed = {handler["function"]["function"]: handler["count"] for handler in row["handlers"] if handler["function"]}
        entered, cursor = {}, {}
        while True:
            page = self.call("get_recording_functions", stream=module.site["stream"], kind="wasm", limit="500", **cursor)
            entered |= {row["function"]["function"]: row["entered"] for row in page["functions"]
                        if row["function"]["module_sha256"] == module.sha256
                        and row["function"]["function"] not in {*observed, module.dispatcher}}
            if not page.get("next_cursor"):
                return observed, entered
            cursor = {"cursor": page["next_cursor"]}

    def write(self, module: Module, entries: list[dict]) -> set[int]:
        """Saves entries and returns the functions where another writer was first."""
        answer = self.call("wasm_annotation_action", body={
            "action": "set_wasm_annotations", "sha256": module.sha256, "entries": entries})
        return {row["function"] for row in answer["not_saved"]}


def entry(function: int, before: str | None, comment: str, **more) -> dict:
    return {"function": function, "expected_comment": before, "comment": comment, **more}


# Lead.

class Lead(Role):
    def survey(self) -> list[Module]:
        """The modules, and for a recorded one its dispatcher, its handlers by use, and its helpers."""
        self.call("get_session_context")
        modules = {}
        for row in self.rows("get_artifacts", "artifacts", kind="wasm", limit=1000):
            if row["sha256"] not in modules:
                modules[row["sha256"]] = Module(row["artifact_id"], row["sha256"], row["session_id"],
                                                self.bodies(row["artifact_id"]))
        listing = self.call("list_recording_streams")
        if listing["recorded"] and listing["recording"]["verdict"] != "complete":
            self.board.partial.append(f"the recording is {listing['recording']['verdict']}, so counts are a lower bound")
        for stream in listing["streams"]:
            self._recorded(str(stream["stream"]), modules)
        return list(modules.values())

    def _recorded(self, stream: str, modules: dict[str, Module]) -> None:
        ranking = self.call("get_recording_dispatchers", stream=stream)
        if not ranking["dispatchers"]:
            return
        first = ranking["dispatchers"][0]
        module = modules.get(first["function"]["module_sha256"])
        if module is None:
            self.board.partial.append(f"stream {stream} ran a module this session does not hold")
            return
        module.dispatcher = first["function"]["function"]
        module.site = {"stream": stream, "kind": "wasm", "id": str(first["function"]["id"]),
                       "function": str(module.dispatcher), "offset": str(first["offset"])}
        module.observed, module.helpers = self.counts(module)

    def release_stale(self, module: Module, older: float) -> tuple[int, set[str]]:
        """Gives back every claim older than `older` seconds, going by the store's clock alone: nothing says
        which workers are alive. Returns how many younger claims are left, and whose were given back.

        Only the claim itself is replaced, nothing newer, so a worker that was only slow has its late note
        refused. A claim on a rejected function carries the reason, which goes back with it."""
        rows, now = {}, {}
        while True:
            page = self.call("get_wasm_annotations", sha256=module.sha256, filter="commented", limit=1000, **now)
            rows.update({row["function"]: row for row in page["rows"]})
            if page["next_after"] is None:
                break
            now = {"after": page["next_after"]}
        entries, owners, young = [], {}, 0
        for function, row in rows.items():
            note = parse(row["analyst_comment"])
            if note.get("status") != "claimed":
                continue
            if page["read_at_ms"] - row.get("comment_updated_at_ms", 0) < older * 1000:
                young += 1
                continue
            left = compose({"status": "rejected", "review": note["review"]}) if "review" in note else ""
            entries.append(entry(function, row["analyst_comment"], left))
            owners[function] = note.get("by", "")
        lost = self.write(module, entries) if entries else set()
        self.board.count("claims taken back", len(entries) - len(lost))
        given = {owner for function, owner in owners.items() if function not in lost}
        with self.board.lock:
            self.board.released |= given
        return young, given

    def carry(self, old: Module, new: Module) -> dict:
        """Moves names and notes to the next build, after looking at what would move."""
        before = self.notes(old, "commented")
        if any(parse(row["analyst_comment"]).get("status") == "claimed" for row in before.values()):
            self.board.problems.append("the old build still has claims, so its result is not finished")
        body = {"action": "carry_wasm_annotations", "artifact_id": old.artifact, "compare_artifact_id": new.artifact}
        plan = self.call("wasm_annotation_action", body={**body, "dry_run": True})
        done = self.call("wasm_annotation_action", body={**body, "dry_run": False})
        if plan["copied"] != done["copied"]:
            self.board.count("carries that differed from their dry run")
        entries = []
        for function, row in self.notes(new).items():
            # A name may have been copied onto a function that already had a note here, so it has its own mark.
            unname = {"name": "", "expected_name": row.get("analyst_name")} if row.get("name_carried_from") == old.sha256 else {}
            if row.get("comment_carried_from") == old.sha256:
                text = self.carried(old, new, function, parse(row["analyst_comment"]))
                entries.append(entry(function, row["analyst_comment"], text, **unname))
            elif unname:
                entries.append({"function": function, **unname})
        for function in self.write(new, entries) if entries else ():
            self.board.problems.append(f"the carried note of f{function} changed while the lead rewrote it")
        new.helpers = {function: 0 for function, row in self.notes(new, "commented").items()
                       if re.match(r"vm_(push|pop)_", parse(row["analyst_comment"]).get("name", ""))}
        return {"copied": done["copied"], "skipped": done["skipped"]}

    def carried(self, old: Module, new: Module, function: int, note: dict[str, str]) -> str:
        """What a carried note becomes. The store marks which notes a carry copied, so no other comes here.

        Nothing was tested in this build, so the name goes back into the note and out of readable code. A
        rejection stays one, with its reason: moving it is no reason to believe it."""
        source = note.get("evidence", "")
        if note.get("status") == "claimed":
            return ""       # nobody is working on this build yet
        if "machine" in note:
            # Its table and its handlers' indexes are the old build's, so a worker reads it again.
            new.dispatcher = function
            return compose({"carried": source})
        note |= {"carried": source, "evidence": cite(new, function), "observed": observation(new, function)}
        if note.get("status") in ("accepted", "offline", "proposed"):
            note |= {"status": "proposed", "by": self.name}
            note.pop("review", None)
        return compose(note)


def claim_text(worker: str, review: str | None = None) -> str:
    return compose({"status": "claimed", "by": worker, "review": review or ""})


def cite(module: Module, function: int) -> str:
    start, end = module.ranges[function]
    return f"session {module.session} artifact {module.artifact} bytes {start}-{end}"


# Workers.

class Died(Exception):
    """The scripted death of a worker, with its claim still on the board."""


class Worker(Role):
    def __init__(self, backend: Backend, board: Board, number: int, think: float):
        super().__init__(backend, board, f"worker-{number}", WORKER)
        self.number, self.think, self.code = number, think, {}
        self.machine: dict[str, int] | None = None

    def readable(self, module: Module, function: int) -> str:
        if function not in self.code:
            self.code[function] = self.call("get_wasm_pseudocode", artifact_id=module.artifact, function=function)["text"]
        return self.code[function]

    def write(self, module: Module, entries: list[dict]) -> set[int]:
        """The store takes a name and refuses the comment beside it, so a worker that writes one may put it
        on somebody else's note. The reviewer would replace it later, which hides the mistake: say it here."""
        if any("name" in row for row in entries):
            self.board.problems.append(f"{self.name} wrote the name field")
        return super().write(module, entries)

    def work(self, module: Module) -> None:
        """Claims, reads and describes until nothing is left that this worker could do."""
        if self.machine is None and not self._dispatcher(module):
            return
        while True:
            rows = self.notes(module)
            notes = {function: parse(row.get("analyst_comment")) for function, row in rows.items()}
            queue = [function for function in self.targets
                     if function in module.ranges and notes.get(function, {}).get("status", "") in ("", "rejected")]
            if not queue:
                if self.board.problems or not any(note.get("status") == "proposed" for function, note in notes.items()
                                                  if function != module.dispatcher):
                    return
                time.sleep(POLL)
                continue
            # Each worker starts somewhere else in the queue, so claims rarely meet.
            turn = (self.number * BATCH) % len(queue)
            mine = self._claim(module, rows, (queue[turn:] + queue[:turn])[:BATCH])
            if mine and self.board.take("worker returns after its claim was given away", next(iter(mine))):
                self._return_late(module, *next(iter(mine.items())))
                continue
            for function, claim in mine.items():
                self._describe(module, function, claim, notes.get(function, {}))

    def _claim(self, module: Module, rows: dict, functions: list[int]) -> dict[int, str]:
        """The claims this worker won, with their text. It names the worker: the store calls a second write
        of one text `unchanged`, not a conflict."""
        saved = {function: rows.get(function, {}).get("analyst_comment") for function in functions}
        claims = {function: claim_text(self.name, parse(text).get("review")) for function, text in saved.items()}
        lost = self.write(module, [entry(function, saved[function], claims[function]) for function in functions])
        self.board.count("claims lost to another worker", len(lost))
        if len(lost) < len(functions) and self.board.take("worker dies with a claim"):
            raise Died
        return {function: text for function, text in claims.items() if function not in lost}

    def _return_late(self, module: Module, function: int, claim: str) -> None:
        """Says nothing until the lead gave the claim away and somebody else took it, then answers wrongly."""
        while not self.board.problems:
            note = parse(self.notes(module).get(function, {}).get("analyst_comment"))
            if note.get("by", self.name) != self.name:
                break
            time.sleep(POLL)
        late = {"status": "proposed", "name": "op_stop", "does": "stop", "evidence": cite(module, function),
                "observed": observation(module, function), "by": self.name}
        if self.write(module, [entry(function, claim, compose(late))]):
            self.board.count("late note refused by the store")
        else:
            self.board.problems.append("a note was saved over another worker's claim")

    def _dispatcher(self, module: Module) -> bool:
        """The first worker describes the machine on its dispatcher. The rest wait for that note."""
        if module.dispatcher is None:
            self.board.problems.append(f"no dispatcher is known in artifact {module.artifact}")
            return False
        while not self.board.problems:
            rows = self.notes(module)
            row = rows.get(module.dispatcher, {})
            note = parse(row.get("analyst_comment"))
            if "machine" in note:
                self.machine = read_machine(note["machine"])
                self.targets = sorted(map(int, note["handlers"].split(" ")), key=lambda f: -module.observed.get(f, 0))
                self.targets = [*module.helpers, *self.targets]
                return True
            if "status" in note or not self._claim(module, rows, [module.dispatcher]):
                time.sleep(POLL)
                continue
            text = self.readable(module, module.dispatcher)
            pc = re.search(r"(t\d+) = i32\.load\(i32\.load\((\d+)\)\)[^}]*call_indirect\(index \1", text)
            stop = re.search(r"br_if L\d+ \(i32\.load\((\d+)\)\)", text)
            sp = next(filter(None, (re.search(r"i32\.store\((\d+)\) = i32\.load\(\1\) \+ 4", self.readable(module, helper))
                                    for helper in module.helpers)), None)
            if not (pc and stop and sp):
                self.board.problems.append("the dispatcher is not a machine this reader knows")
                return False
            time.sleep(self.think)
            reader = Reader({"pc": int(pc[2]), "sp": int(sp[1]), "stop": int(stop[1])},
                            lambda index: self.readable(module, index), {})
            scratch = sorted({int(at) for helper in module.helpers
                              for at in re.findall(r"mem\[(\d+)\]", reader.claim(helper, True))})
            note = {"status": "proposed", "name": "vm_dispatch", "does": DISPATCHES,
                    "machine": f"pc={pc[2]} sp={sp[1]} stop={stop[1]} scratch={','.join(map(str, scratch))}",
                    "handlers": " ".join(map(str, self._table(module))),
                    "evidence": cite(module, module.dispatcher), "by": self.name,
                    "observed": dispatches(module), "carried": note.get("carried", "")}
            self.write(module, [entry(module.dispatcher, claim_text(self.name), compose(note))])
        return False

    def _table(self, module: Module) -> list[int]:
        """The functions of the module's tables, which hold handlers no run chose."""
        functions, offset = set(module.observed), 0
        while offset is not None:
            page = self.call("inspect_wasm", artifact_id=module.artifact, sections="element", row_offset=offset)
            for row in page["rows"]:
                if row["kind"] != "element_item" or row["table"] is None:
                    continue
                if row["holds"] == "function":
                    functions.add(row["target_function_index"])
                elif row["holds"] == "not_resolved":
                    self.board.partial.append("a table item that is an expression was left out")
            offset = page["row_window"]["next_offset"]
        return sorted(functions & set(module.ranges))

    def _describe(self, module: Module, function: int, claim: str, last: dict) -> None:
        """Reads one function and proposes a name and a note for it, both in the comment."""
        names = {row["analyst_name"]: index for index, row in self.notes(module, "named").items()}
        self.code.pop(function, None)
        reader = Reader(self.machine, lambda index: self.readable(module, index), names)
        time.sleep(self.think)
        try:
            does = reader.claim(function, function in module.helpers)
        except Unclear:
            self.board.count("functions a worker could not read")
            self.write(module, [entry(function, claim, compose(
                {"status": "open", "evidence": cite(module, function), "by": self.name}))])
            return
        note = {"status": "proposed", "name": name_for(does, function), "does": does, "evidence": cite(module, function),
                "observed": observation(module, function), "by": self.name}
        ran = function in module.observed
        fault = None if "review" in last or function in module.helpers else self.board.plant(does, ran, function)
        if fault:
            FAULTS[fault].spoil(note)
        elif ran and self.board.take("pasted credential", function):
            try:
                self.write(module, [entry(function, claim, "key: Authorization: Bearer " + "Abcd1234" * 4)])
                self.board.problems.append("the store took a pasted credential")
            except Refused:
                self.board.count("pasted credential refused by the store")
        if self.write(module, [entry(function, claim, compose(note))]):
            self.board.count("claims taken over while working")


def words(*values: int) -> bytes:
    return struct.pack(f"<{len(values)}I", *values)


def dispatches(module: Module) -> str:
    return (f"stream {module.site['stream']} dispatches at byte {module.site['offset']}" if module.site
            else "not recorded in this build")


MACHINE = re.compile(r"pc=(\d+) sp=(\d+) stop=(\d+) scratch=(\d+(?:,\d+)*)")


def read_machine(line: str) -> dict:
    """The addresses of the machine. `scratch` are words its helpers use, which a handler may leave changed."""
    match = MACHINE.fullmatch(line)
    if not match:
        raise ValueError("the machine line has another form")
    return {"pc": int(match[1]), "sp": int(match[2]), "stop": int(match[3]),
            "scratch": [int(at) for at in match[4].split(",")]}


# Reviewer.

class Rejected(Exception):
    """`check` is the word a rejection starts with: format, citation, observation, run or name.

    The reason never repeats the note: what is wrong with it may be that it holds a captured value."""

    def __init__(self, check: str, why: str):
        super().__init__(f"{check}: {why}")
        self.check = check


class Reviewer(Role):
    """Tests proposals. It reads the ranges and counts itself, and takes only the module from the brief."""

    def __init__(self, backend: Backend, board: Board, seed: int):
        super().__init__(backend, board, "reviewer", WORKER)
        self.random = random.Random(seed)
        self.machine: dict | None = None
        self.start: bytes | None = None       # memory 0 as the module leaves it, before any call

    def look(self, brief: Module) -> Module:
        module = Module(brief.artifact, brief.sha256, brief.session, self.bodies(brief.artifact), brief.dispatcher,
                        brief.site, helpers=brief.helpers)
        if module.site:
            module.observed, module.helpers = self.counts(module)
        return module

    def review(self, brief: Module, finished: threading.Event) -> None:
        """Judges proposals until the lead says the workers are done and none is left."""
        module = self.look(brief)
        while True:
            last = finished.is_set()
            waiting = 0
            rows = self.notes(module)
            for function, row in rows.items():
                note = parse(row.get("analyst_comment"))
                if function == module.dispatcher:
                    if "machine" in note:
                        self.machine = read_machine(note["machine"])
                elif note.get("status") == "proposed" and self.machine:
                    waiting += 1
                    self.judge(module, function, row, rows)
            if last and not waiting:
                return
            time.sleep(0 if waiting else POLL)

    def judge(self, module: Module, function: int, row: dict, rows: dict[int, dict]) -> None:
        before, shown = row["analyst_comment"], row.get("analyst_name")
        note = parse(before)
        try:
            self.check(module, function, before)
            if any(other != function and there.get("analyst_name") == note["name"] for other, there in rows.items()):
                raise Rejected("name", "another function of the module has it")
        except Rejected as error:
            # Nothing the worker wrote is kept, because any of it may be the value that must not spread.
            note, name = {"status": "rejected", "evidence": cite(module, function), "review": str(error)}, ""
            with self.board.lock:
                self.board.rejected.append({"function": function, "check": error.check, "why": str(error)})
        else:
            seen = module.site is not None and (function in module.observed or function in module.helpers)
            name = note["name"]
            note |= {"status": "accepted" if seen else "offline",
                     "review": "ran as described on test states" + (" and is in the recording" if seen else "; never observed")}
        # The note first: only whoever still holds it may set the name.
        if self.write(module, [entry(function, before, compose(note))]):
            self.board.count("proposals changed during review")
        elif name != (shown or "") and self.write(module, [{"function": function, "name": name, "expected_name": shown}]):
            self.board.problems.append(f"somebody else named f{function}")
        else:
            row["analyst_name"] = name

    def check(self, module: Module, function: int, text: str) -> None:
        """Each test reads the module or the recording. None reads another agent's opinion."""
        note = parse(text)
        # Written back, a note must be the same text: no line twice, none out of place, none without a key.
        if compose(note) != text or "" in note or not {"status", "name", "does", "evidence", "observed", "by"} <= set(note) \
                or set(note) - {"status", "name", "does", "evidence", "observed", "by", "carried"}:
            raise Rejected("format", "a line that has no place here, or one that is missing")
        if not re.fullmatch(r"(worker-\d{1,4}|lead)", note["by"]) or not re.fullmatch(SPOTS, note.get("carried", "session 1 artifact 1 bytes 1-1")):
            raise Rejected("format", "the author or the carried citation has another form")
        if note["evidence"] != cite(module, function):
            raise Rejected("citation", f"the cited bytes are not function {function}")
        if note["observed"] != observation(module, function):
            raise Rejected("observation", f"the recording says: {observation(module, function)}")
        for stack, operand in self.states("mem[k" in note["does"]):
            try:
                self.run(module, function, note["does"], stack, operand)
            except ValueError as error:
                raise Rejected("format", str(error)) from error
        # After the run, so the effect that decides the name is a tested one.
        if note["name"] != name_for(note["does"], function):
            raise Rejected("name", f"the tested effect is called {name_for(note['does'], function)}")

    def states(self, operand_is_address: bool) -> list[tuple[list[int], int]]:
        """Stacks and operands. Each edge pair is (under, top) of the stack, and turned round (top, operand).

        The operand of the first four has nothing to do with the stack, so taking one for the other shows."""
        big, small = self.random.randrange(1 << 20, 1 << 31), self.random.randrange(5, 31)
        states = [([9, left, right], self.random.randrange(33, 1 << 20))
                  for left, right in ((big, small), (small, big), (small, small), (big, 0))]
        states += [([9, big, small], small)] + [([9, left, right], left) for left, right in EDGES]
        return [(stack, 4 * (index + 2)) for index, (stack, _) in enumerate(states)] if operand_is_address else states

    def beginning(self, module: Module, function: int) -> bytes:
        """Memory 0 before a call. One unit of fuel stops the function before it can store anything."""
        if self.start is None:
            def ask(length: int) -> dict:
                return self.call("run_wasm_function", body={
                    "artifact_id": module.artifact, "sha256": module.sha256, "confirm_offline_execution": True,
                    "function_index": function, "limits": {"fuel": 1}, "memory_reads": [{"offset": 0, "length": length}]})
            answer = ask(65536 * ask(1)["memory_pages_after"])
            if answer["outcome"]["status"] != "fuel_exhausted":
                raise RuntimeError("the function ran on one unit of fuel, so its first memory is not known")
            text, start = "", 0
            while start is not None:
                page = self.call("get_wasm_run_memory", run_id=answer["run_id"], read=0, start=start, length=32768)
                text, start = text + page["hex"], page["next_start"]
            self.start = bytes.fromhex(text)
        return self.start

    def run(self, module: Module, function: int, does: str, stack: list[int], operand: int) -> None:
        """Runs the function offline from one state and compares the whole of memory with the claim."""
        pc, sp, stop = (self.machine[key] for key in ("pc", "sp", "stop"))
        bottom = SPARE + 1024
        image = bytearray(self.beginning(module, function))
        # No zeros where the machine lives: a store of zero, or a read the claim does not name, has to show.
        noise = self.random.randbytes(1024)
        # In order: the machine's own words go on top of the noise.
        writes = [(0, noise), (pc, words(SPARE)), (sp, words(bottom + 4 * len(stack))), (stop, words(0)),
                  (SPARE, words(operand, 0xAAAA, 0xBBBB)), (bottom, words(*stack))]

        def put(at: int, data: bytes) -> None:
            image[at:at + len(data)] = data
        for at, data in writes:
            put(at, data)
        first = bytes(image)

        def word(address: int) -> int:
            if address + 4 > len(first):
                raise Undefined("outside memory")
            return int.from_bytes(first[address:address + 4], "little")
        try:
            after = predict(does, State(SPARE, stack, read=word), operand)
        except Undefined:
            after = None
        wanted, quiet = {}, []
        if after:
            wanted = {"the program counter": (pc, words(after.pc)), "the stack depth": (sp, words(bottom + 4 * len(after.stack))),
                      "the stop flag": (stop, words(int(after.stopped))),
                      **{f"memory at {at}": (at, words(value)) for at, value in after.memory.items()}}
            if after.stack:
                wanted["the stack"] = (bottom, words(*after.stack))
            # Allowed to differ: what was popped and lies above the top, and for a handler the helpers' scratch words.
            free = [(at, at + 4) for at in self.machine["scratch"] if function not in module.helpers and at not in after.memory]
            free.append((bottom + 4 * len(after.stack), bottom + 4 * max(len(stack), len(after.stack))))
            for at, data in wanted.values():
                put(at, data)
            edge = 0
            for start, end in [*sorted(free), (len(image), len(image))]:
                if start > edge:
                    quiet.append((edge, start))
                edge = max(edge, end)
        # Only the calls the claim names get a stub, so another one traps.
        stubs = [{"module": name.split(".")[0], "field": name.split(".")[1], "results": []}
                 for name in set(re.findall(r"call (\S+?\.\S+?)(?:;|$)", does))]
        answer = self.call("run_wasm_function", body={
            "artifact_id": module.artifact, "sha256": module.sha256, "confirm_offline_execution": True,
            "function_index": function, "imports": stubs,
            "memory_writes": [{"offset": at, "hex": data.hex()} for at, data in writes],
            "memory_reads": [{"offset": at, "length": len(data)} for at, data in wanted.values()]
            + [{"offset": start, "length": end - start} for start, end in quiet],
            "expect": {"memory": [{"read": index, "hex": data.hex()} for index, (_, data) in enumerate(wanted.values())]}})
        status = answer["outcome"]["status"]
        if (status == "returned") != (after is not None) or status not in ("returned", "trap"):
            raise Rejected("run", f"the function ended with {status}")
        if after is None:
            return
        wrong = [name for name, row in zip(wanted, answer["expectation"]["memory"]) if not row["match"]]
        if answer["import_calls_total"] != after.calls:
            wrong.append("the calls out")
        # Everything else is compared by digest, so a large memory costs no large answer.
        if not wrong and any(row["sha256"] != hashlib.sha256(image[start:end]).hexdigest()
                             for (start, end), row in zip(quiet, answer["memory_reads"][len(wanted):])):
            wrong.append("memory the note does not name")
        if wrong:
            raise Rejected("run", f"{' and '.join(wrong)} came out different")

    def walk(self, module: Module, program: str) -> dict:
        """Follows the captured program through the accepted notes and compares the order with the recording.

        It shows that the notes account for the length of every instruction and for every jump the program
        took. It does not show what a handler computes: a wrong value matters here only when it decides a
        jump. The recording holds no values, so the offline runs are the only test of the effects.
        Where the program sat in memory is not in the artifact, so each base that a jump allows is tried."""
        text = self.call("get_artifact_text", artifact_id=program, encoding="hex", length=32768)["text"]
        words = [value for value, in struct.iter_unpack("<I", bytes.fromhex(text))]
        order, cursor = [], {}
        while True:
            page = self.call("get_recording_dispatchers", **module.site, limit="500", **cursor)["sequence"]
            order += [int(row["handler"].rsplit(":", 1)[1]) if row["handler"] else None for row in page["choices"]]
            if page["exhausted"]:
                break
            cursor = {"cursor": page["next_cursor"]}
        self.check_dispatcher(module)
        effects = {function: parse(row["analyst_comment"]) for function, row in self.notes(module, "commented").items()}
        effects = {function: note["does"] for function, note in effects.items() if note.get("status") == "accepted"}
        jump = next((at for at, function in enumerate(order) if effects.get(function) == "jump k"), None)
        best = (0, "no jump fixes where the program was in memory")
        for base in sorted({value - 4 * at for value in words for at in range(len(words))
                            if value >= 4 * at and value % 4 == 0}) if jump is not None else []:
            steps, why = follow(words, order, effects, base)
            if steps > best[0]:
                best = (steps, why)
            if why is None:
                break
        result = {"steps": len(order), "in_order": best[0], "stopped": best[1]}
        if best[1] is None:
            row = self.notes(module)[module.dispatcher]
            note = parse(row["analyst_comment"])
            note.update(status="accepted", review=f"the notes give the order of all {len(order)} recorded steps, not their values")
            if self.write(module, [entry(module.dispatcher, row["analyst_comment"], compose(note), name=note["name"],
                                         expected_name=row.get("analyst_name"))]):
                self.board.problems.append("the dispatcher's note changed during review")
        return result

    def check_dispatcher(self, brief: Module) -> None:
        """The dispatcher's note has its own fixed lines. Every handler that ran as described tested its addresses."""
        module = self.look(brief)
        text = self.notes(module)[module.dispatcher]["analyst_comment"]
        note = parse(text)
        used = {int(at) for function, row in self.notes(module, "commented").items() if function in module.helpers
                for at in re.findall(r"mem\[(\d+)\]", parse(row["analyst_comment"]).get("does", ""))}
        listed = note.get("handlers", "")
        if (compose(note) != text or note.get("name") != "vm_dispatch" or note.get("does") != DISPATCHES
                or note.get("evidence") != cite(module, module.dispatcher) or note.get("observed") != dispatches(module)
                or not re.fullmatch(r"worker-\d{1,4}", note.get("by", "")) or not re.fullmatch(r"\d+( \d+)*", listed)
                or set(note) != {"status", "name", "does", "machine", "handlers", "evidence", "observed", "by"}
                or not set(module.observed) <= set(map(int, listed.split(" "))) <= set(module.ranges)
                or not set(read_machine(note["machine"])["scratch"]) <= used):
            self.board.problems.append("the dispatcher's note does not hold")


def follow(words: list[int], order: list[int | None], effects: dict[int, str], base: int) -> tuple[int, str | None]:
    """How many recorded steps the notes explain for a program at `base`, and what stopped them."""
    state, opcodes = State(base, []), {}
    for step, function in enumerate(order):
        at = (state.pc - base) // 4
        if state.stopped or not 0 <= at < len(words) or state.pc % 4:
            return step, "the program left the captured bytes"
        # One opcode is one handler, which is learned from the first time and must hold after it.
        if opcodes.setdefault(words[at], function) != function:
            return step, f"opcode {words[at]} chose f{opcodes[words[at]]} before and f{function} at step {step}"
        if function not in effects:
            return step, f"f{function} has no accepted note"
        state.pc += 4
        try:
            state = predict(effects[function], state, words[at + 1] if at + 1 < len(words) else 0)
        except (ValueError, Undefined) as error:
            return step, f"f{function}: {error}"
    return (len(order), None) if state.stopped else (len(order), "the program had not stopped where the recording ends")


# The run.

def _team(backend: Backend, board: Board, lead: Lead, module: Module, workers: int, think: float, seed: int) -> None:
    """Workers and a reviewer on one module until nothing is left to claim."""
    finished = threading.Event()

    def guarded(role, act) -> None:
        try:
            with role:
                act(role)
        except Died:
            board.died.append(role.name)
        except (McpError, Refused, KeyError, ValueError, IndexError, TypeError) as error:
            with board.lock:
                board.problems.append(f"{role.name}: {type(error).__name__}: {error}")

    def start(role, act) -> threading.Thread:
        thread = threading.Thread(target=guarded, args=(role, act), daemon=True)
        thread.start()
        return thread

    def hire(number: int) -> threading.Thread:
        return start(Worker(backend, board, number, think), lambda role: role.work(module))
    reviewer = start(Reviewer(backend, board, seed), lambda role: role.review(module, finished))
    team = [hire(number) for number in range(1, workers + 1)]
    stale, replaced = max(CLAIM_STALE, 2 * BATCH * think), set()
    while True:
        working = any(thread.is_alive() for thread in team)
        # At once and not at the end: every other worker may be waiting for what a silent one had claimed.
        young, given = lead.release_stale(module, stale)
        if given - replaced or given and not working:
            replaced |= given
            team.append(hire(len(team) + 1))
        elif not working and not young:
            break
        time.sleep(4 * POLL)
    finished.set()
    reviewer.join()


def expected_names(vm: owned_vm.Vm, changed: bool) -> dict[int, str]:
    """The right name of each handler, for scoring only."""
    other = {"host_call": "op_call_report", "halt": "op_stop"}
    altered = owned_vm.CHANGED_IN_B if changed else set()
    for index in range(8):
        other[f"mix_{index}"] = f"op_mix_{0x9E37 + index * 0x101 + (0x11 if f'mix_{index}' in altered else 0):x}"
    return {index: other.get(name, f"op_{name}") for index, name in vm.truth.items()}


def score(lead: Lead, module: Module, vm: owned_vm.Vm, changed: bool) -> dict:
    rows, right = lead.notes(module), expected_names(vm, changed)
    notes = {function: parse(row.get("analyst_comment")) for function, row in rows.items()}
    # A name in readable code must be the one of a tested note, in the handlers and everywhere else.
    untested = [function for function, row in rows.items() if row.get("analyst_name") and not (
        notes[function].get("status") in ("accepted", "offline") and notes[function].get("name") == row["analyst_name"])]
    return {"handlers": len(right), "named": sum(1 for f in right if rows.get(f, {}).get("analyst_name")),
            "right": sum(1 for f, name in right.items() if rows.get(f, {}).get("analyst_name") == name),
            "status": dict(Counter(notes.get(function, {}).get("status", "none") for function in right)),
            "names_without_a_test": untested}


def judged(board: Board) -> tuple[dict[str, dict[str, int]], list[str], list[dict]]:
    """For each kind of fault how many were planted and caught, the ones missed, and right notes rejected."""
    left, kinds, missed = list(board.rejected), {}, []
    store = {"pasted credential": "pasted credential refused by the store",
             "worker returns after its claim was given away": "late note refused by the store"}
    for name, function in board.made.items():
        fault = FAULTS[name]
        found = next((row for row in left if row["function"] == function and row["check"] == fault.check), None)
        if found:
            left.remove(found)
        if fault.check:
            caught = found is not None
        elif name == "worker dies with a claim":
            caught = bool(board.died) and set(board.died) <= board.released
        else:
            caught = board.events[store[name]] > 0
        row = kinds.setdefault(fault.kind, {"planted": 0, "caught": 0})
        row["planted"] += 1
        row["caught"] += caught
        if not caught:
            missed.append(name)
    return kinds, missed, left


def run(backend: Backend, builds: list[owned_vm.Vm], workers: int, *, think: float = 0, seed: int = 1,
        faults: list[str] = tuple(FAULTS)) -> dict:
    """The whole playbook on a session that `owned_vm.write_session` wrote. `builds` only scores it."""
    board = Board(faults)
    started = time.monotonic()
    with Lead(backend, board, "lead", LEAD) as lead:
        backend.wait_for_index(lead.client)
        modules = lead.survey()
        old = next(module for module in modules if module.site)
        new = next(module for module in modules if module is not old)
        surveyed = time.monotonic()
        _team(backend, board, lead, old, workers, think, seed)
        with Reviewer(backend, board, seed) as reviewer:
            walk = reviewer.walk(old, owned_vm.BYTECODE)
        first = time.monotonic()
        result = {"workers": workers, "seconds_reading_each": think, "build_a": score(lead, old, builds[0], False), "walk": walk}
        carried = lead.carry(old, new)
        _team(backend, board, lead, new, workers, think, seed + 1)
        result |= {"carried": carried, "build_b": score(lead, new, builds[1], True)}
    kinds, missed, wrongly = judged(board)
    return result | {
        "faults": kinds, "faults_missed": missed, "faults_not_planted": board.faults, "rejections": board.rejected,
        "right_claims_rejected": wrongly, "events": dict(board.events), "calls": sum(board.calls.values()),
        "calls_by_tool": dict(board.calls),
        "seconds": {"survey": round(surveyed - started, 2), "build_a": round(first - surveyed, 2),
                    "build_b": round(time.monotonic() - first, 2)},
        "partial": board.partial, "problems": board.problems,
    }


def holds(report: dict) -> bool:
    """Every handler named rightly in both builds, every fault found, nothing right rejected, the order explained."""
    return (not report["problems"] and not report["faults_missed"] and not report["faults_not_planted"]
            and not report["right_claims_rejected"] and report["walk"]["stopped"] is None
            and all(report[title]["right"] == report[title]["handlers"] and not report[title]["names_without_a_test"]
                    and set(report[title]["status"]) <= {"accepted", "offline"} for title in ("build_a", "build_b")))
