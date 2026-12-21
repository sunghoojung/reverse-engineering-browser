"""The roles of `docs/development/agent-swarm-playbook.md` as scripts, run on the owned machine.

A lead surveys, workers claim and describe handlers, a reviewer tests each claim
against the module and the recording, and the lead carries the result to the
next build. Every role is its own `reb-api mcp` connection with the permission
its step needs, and the roles meet only in the annotation store.

The workers are not models. They read the readable code with a small parser, and
on purpose make the mistakes in `FAULTS`, once each, so a run shows whether the
review finds them. A run says nothing about how well a model reads code; it says
whether the steps and the operations hold together.
"""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass, field
import random
import re
import struct
import threading
import time

from . import owned_vm
from .backend import Backend
from .reading import WORD, Reader, State, Unclear, Undefined, name_for, predict
from vmre_kit.mcp import McpError, Refused

LEAD = ("--permission", "auto")
WORKER = ("--allow-effects", "--allow-content")
KEYS = ("status", "does", "machine", "handlers", "evidence", "observed", "by", "review", "carried")
BATCH = 3
SPARE = 0xC000         # where the reviewer puts its own test program and stack in the offline memory
POLL = 0.05

# What a worker gets wrong, and the word of the review that has to answer it.
FAULTS = {
    "swapped operands": "run",
    "wrong operand count": "run",
    "wrong byte range": "citation",
    "never observed": "observation",
    "captured bytes in the note": "format",
    "pasted credential": None,        # the store refuses it, so no reviewer ever sees it
    "worker dies with a claim": None,  # the lead gives the claim back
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
    helpers: list[int] = field(default_factory=list)


class Board:
    """Counts of what happened, and the faults still to be made. The roles share nothing else."""

    def __init__(self, faults: list[str]):
        self.lock = threading.Lock()
        self.faults, self.calls = list(faults), Counter()
        self.events: Counter = Counter()
        self.rejected: list[dict] = []
        self.made: list[str] = []
        self.partial: list[str] = []      # what the session could not say
        self.problems: list[str] = []     # what stops a role

    def take(self, fault: str) -> bool:
        """True once for each fault of the run."""
        with self.lock:
            if fault not in self.faults:
                return False
            self.faults.remove(fault)
            self.made.append(fault)
            return True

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

    def notes(self, module: Module, which: str = "annotated") -> dict[int, dict]:
        rows, after = {}, {}
        while True:
            # By digest the store answers alone. By artifact it reads the module too, for byte ranges not needed here.
            page = self.call("get_wasm_annotations", sha256=module.sha256, filter=which, limit=1000, **after)
            rows.update({row["function"]: row for row in page["rows"]})
            if page["next_after"] is None:
                return rows
            after = {"after": page["next_after"]}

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
        rows = [row for row in self.call("get_artifacts", kind="wasm", limit=1000)["artifacts"]]
        modules = {}
        for row in rows:
            listing = self.call("get_wasm_functions", artifact_id=row["artifact_id"])
            modules.setdefault(row["sha256"], Module(row["artifact_id"], row["sha256"], row["session_id"],
                                                     {index: (start, end) for index, start, end, _ in listing["functions"]}))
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
        module.observed = {row["function"]["function"]: row["count"] for row in first["handlers"] if row["function"]}
        cursor = {}
        while True:
            page = self.call("get_recording_functions", stream=stream, kind="wasm", limit="500", **cursor)
            module.helpers += [row["function"]["function"] for row in page["functions"]
                               if row["function"]["module_sha256"] == module.sha256
                               and row["function"]["function"] not in module.observed
                               and row["function"]["function"] != module.dispatcher]
            if not page.get("next_cursor"):
                return
            cursor = {"cursor": page["next_cursor"]}

    def take_back(self, module: Module, worker: str) -> None:
        """Clears the claims of a worker that is gone. Only the claim itself is replaced, nothing newer."""
        text = claim_text(worker)
        stale = [function for function, row in self.notes(module, "commented").items() if row["analyst_comment"] == text]
        lost = self.write(module, [entry(function, text, "") for function in stale]) if stale else set()
        self.board.count("claims taken back", len(stale) - len(lost))

    def carry(self, old: Module, new: Module) -> dict:
        """Moves names and notes to the next build, after looking at what would move."""
        body = {"action": "carry_wasm_annotations", "artifact_id": old.artifact, "compare_artifact_id": new.artifact}
        plan = self.call("wasm_annotation_action", body={**body, "dry_run": True})
        done = self.call("wasm_annotation_action", body={**body, "dry_run": False})
        if plan["copied"] != done["copied"]:
            self.board.problems.append("the carry copied something other than its dry run said")
        # A carried note still cites the old build, so it is a proposal here until the reviewer has run it.
        entries = []
        for function, row in self.notes(new, "commented").items():
            note = parse(row["analyst_comment"])
            if note.get("evidence") == cite(new, function):
                continue
            if "machine" in note:
                # Its table and its handlers' indexes are the old build's, so a worker reads it again.
                new.dispatcher = function
                entries.append(entry(function, row["analyst_comment"], compose({"carried": note["evidence"]})))
                continue
            note.update(status="proposed", carried=note.get("evidence", "an uncited note"), evidence=cite(new, function),
                        observed="not recorded in this build", by=self.name)
            note.pop("review", None)
            entries.append(entry(function, row["analyst_comment"], compose(note)))
        if entries and self.write(new, entries):
            self.board.problems.append("a carried note changed while the lead rewrote it")
        new.helpers = [function for function, row in self.notes(new, "named").items()
                       if re.match(r"vm_(push|pop)_", row["analyst_name"])]
        return {"copied": done["copied"], "skipped": done["skipped"]}


def claim_text(worker: str) -> str:
    return compose({"status": "claimed", "by": worker})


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
            for function in self._claim(module, rows, (queue[turn:] + queue[:turn])[:BATCH]):
                self._describe(module, function, notes.get(function, {}))

    def _claim(self, module: Module, rows: dict, functions: list[int]) -> list[int]:
        """The claim names its worker: the store calls a second write of one text `unchanged`, not a conflict."""
        lost = self.write(module, [entry(function, rows.get(function, {}).get("analyst_comment"), claim_text(self.name))
                                   for function in functions])
        self.board.count("claims lost to another worker", len(lost))
        if len(lost) < len(functions) and self.board.take("worker dies with a claim"):
            raise Died
        return [function for function in functions if function not in lost]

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
                self.machine = {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", note["machine"])}
                self.targets = sorted(map(int, note["handlers"].split(" ")), key=lambda f: -module.observed.get(f, 0))
                self.targets = module.helpers + self.targets
                return True
            if note.get("status") or module.dispatcher not in self._claim(module, rows, [module.dispatcher]):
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
            note = {"status": "proposed", "does": "reads the word at pc, steps over it and calls that table entry",
                    "machine": f"pc={pc[2]} sp={sp[1]} stop={stop[1]}",
                    "handlers": " ".join(map(str, self._table(module))),
                    "evidence": cite(module, module.dispatcher), "by": self.name,
                    "observed": f"stream {module.site['stream']} dispatches at byte {module.site['offset']}"
                    if module.site else "not recorded in this build", "carried": note.get("carried", "")}
            self.write(module, [entry(module.dispatcher, claim_text(self.name), compose(note), name="vm_dispatch")])
        return False

    def _table(self, module: Module) -> list[int]:
        """The functions of the table, which holds handlers no run chose.

        No operation lists a segment's functions, so this decodes the element section's bytes."""
        found = self.call("search_wasm_inspection", artifact_id=module.artifact, q="element segment", match_limit=10)
        functions = set(module.observed)
        for row in found["matches"]:
            data = bytes.fromhex(self.call("get_artifact_text", artifact_id=module.artifact, encoding="hex",
                                           offset=row["byte_offset"], length=32768)["text"])
            at = 0

            def number() -> int:
                nonlocal at
                value = shift = 0
                while True:
                    byte, at = data[at], at + 1
                    value, shift = value | (byte & 0x7F) << shift, shift + 7
                    if byte < 0x80:
                        return value
            if number() != 0 or data[at] != 0x41:
                self.board.partial.append("a table segment of another form was left out")
                continue
            at += 1
            number()
            at += 1
            functions |= {number() for _ in range(number())}
        return sorted(functions & set(module.ranges))

    def _describe(self, module: Module, function: int, last: dict) -> None:
        """Reads one function and proposes a name and a note for it."""
        names = {row["analyst_name"]: index for index, row in self.notes(module, "named").items()}
        self.code.pop(function, None)
        reader = Reader(self.machine, lambda index: self.readable(module, index), names)
        time.sleep(self.think)
        try:
            does = reader.claim(function, function in module.helpers)
        except Unclear as error:
            self.board.count("functions a worker could not read")
            self.write(module, [entry(function, claim_text(self.name), compose(
                {"status": "open", "evidence": cite(module, function), "by": self.name, "review": f"not read: {error}"}))])
            return
        count = module.observed.get(function)
        note = {"status": "proposed", "does": does, "evidence": cite(module, function), "by": self.name,
                "observed": f"stream {module.site['stream']} handler x{count}" if count
                else "not recorded in this build" if module.site is None else "called by handlers" if function in module.helpers else "never chosen in the recording"}
        name = name_for(does, function)
        # Name and comment are compared apart, so a name without this would land even when the claim was lost.
        saved = next((text for text, index in names.items() if index == function), None)
        if not last.get("review"):
            self._spoil(module, function, note)
        if count and self.board.take("pasted credential"):
            try:
                self.write(module, [entry(function, claim_text(self.name), "key: Authorization: Bearer " + "Abcd1234" * 4)])
                self.board.problems.append("the store took a pasted credential")
            except Refused:
                self.board.count("pasted credential refused by the store")
        if self.write(module, [entry(function, claim_text(self.name), compose(note), name=name,
                                     expected_name=saved)]):
            self.board.count("claims taken over while working")

    def _spoil(self, module: Module, function: int, note: dict) -> None:
        """One mistake of `FAULTS`, when this function allows it and it was not made yet."""
        does, start_end = note["does"], module.ranges[function]
        if re.search(r"s2 (-|/|%|<|>|>>) s1", does) and module.observed.get(function) and self.board.take("swapped operands"):
            note["does"] = re.sub(r"s2 (\S+) s1", r"s1 \1 s2", does)
        elif does.startswith("words 1; ") and module.observed.get(function) and self.board.take("wrong operand count"):
            note["does"] = does.replace("words 1", "words 2")
        elif module.observed.get(function) and self.board.take("wrong byte range"):
            note["evidence"] = note["evidence"].replace(f"-{start_end[1]}", f"-{start_end[1] + 9}")
        elif note["observed"].startswith("never") and self.board.take("never observed"):
            note["observed"] = f"stream {module.site['stream']} handler x12"
        elif module.observed.get(function) and self.board.take("captured bytes in the note"):
            note[""] = "the program starts 16 00 00 00 28 00 00 00"


# Reviewer.

class Rejected(Exception):
    """`check` is the word a rejection starts with: format, citation, observation or run."""

    def __init__(self, check: str, why: str):
        super().__init__(f"{check}: {why}")
        self.check = check


class Reviewer(Role):
    def __init__(self, backend: Backend, board: Board, seed: int):
        super().__init__(backend, board, "reviewer", WORKER)
        self.random = random.Random(seed)
        self.machine: dict[str, int] | None = None

    def review(self, module: Module, finished: threading.Event) -> None:
        """Judges proposals until the lead says the workers are done and none is left."""
        while True:
            last = finished.is_set()
            waiting = 0
            for function, row in self.notes(module, "commented").items():
                note = parse(row["analyst_comment"])
                if function == module.dispatcher and "machine" in note:
                    self.machine = {key: int(value) for key, value in re.findall(r"(\w+)=(\d+)", note["machine"])}
                elif note.get("status") == "proposed" and self.machine:
                    waiting += 1
                    self.judge(module, function, row)
            if last and not waiting:
                return
            time.sleep(0 if waiting else POLL)

    def judge(self, module: Module, function: int, row: dict) -> None:
        before, note = row["analyst_comment"], parse(row["analyst_comment"])
        try:
            self.check(module, function, note)
        except Rejected as error:
            note.update(status="rejected", review=str(error))
            # A line the format has no place for may be a captured value, so it is not kept.
            note.pop("", None)
            with self.board.lock:
                self.board.rejected.append({"function": function, "check": error.check, "why": str(error)})
        else:
            seen = module.site is not None and (function in module.observed or function in module.helpers)
            note.update(status="accepted" if seen else "offline",
                        review="ran as described on test states" + (" and is in the recording" if seen else "; never observed"))
        if self.write(module, [entry(function, before, compose(note))]):
            self.board.count("proposals changed during review")

    def check(self, module: Module, function: int, note: dict) -> None:
        """Each test reads the module or the recording. None reads another agent's opinion."""
        if "" in note or not {"does", "evidence", "observed", "by"} <= set(note):
            raise Rejected("format", "a line without a known key, or a missing one")
        if note["evidence"] != cite(module, function):
            raise Rejected("citation", f"the cited bytes are not function {function}")
        claimed = re.fullmatch(r"stream (\d+) handler x(\d+)", note["observed"])
        if claimed and (module.site is None or claimed[1] != module.site["stream"]
                        or int(claimed[2]) != module.observed.get(function, 0)):
            raise Rejected("observation", f"the recording chose this handler {module.observed.get(function, 0)} times")
        # Equal, unequal both ways, and zero on top, so a comparison or a branch goes both ways.
        big, small = self.random.randrange(1 << 20, 1 << 31), self.random.randrange(5, 31)
        tried = 0
        for stack, operand in (([9, big, small], 4 * self.random.randrange(1, 90)), ([9, small, big], small * 4),
                               ([9, small, small], small), ([9, big, 0], 8)):
            try:
                self.run(module, function, note["does"], stack, operand)
                tried += 1
            except Undefined:
                continue
            except ValueError as error:
                raise Rejected("format", str(error)) from error
        if not tried:
            raise Rejected("run", "no test state has a value for this effect")

    def run(self, module: Module, function: int, does: str, stack: list[int], operand: int) -> None:
        """Runs the function offline from one state and compares all the claim speaks of."""
        pc, sp, stop = (self.machine[key] for key in ("pc", "sp", "stop"))
        cells = {int(at): self.random.randrange(1, WORD) for at in re.findall(r"mem\[(\d+)\]", does)}
        cells |= {operand + int(at): self.random.randrange(1, WORD) for at in re.findall(r"mem\[k \+ (\d+)\]", does)}
        after = predict(does, State(SPARE, stack, cells), operand)

        def words(*values: int) -> str:
            return struct.pack(f"<{len(values)}I", *values).hex()
        bottom = SPARE + 1024
        writes = {pc: words(SPARE), sp: words(bottom + 4 * len(stack)), stop: words(0),
                  SPARE: words(operand, 0xAAAA, 0xBBBB), bottom: words(*stack),
                  **{at: words(value) for at, value in cells.items()}}
        wanted = {"the program counter": (pc, words(after.pc)), "the stack depth": (sp, words(bottom + 4 * len(after.stack))),
                  "the stop flag": (stop, words(int(after.stopped))),
                  **{f"memory at {at}": (at, words(value)) for at, value in after.memory.items()}}
        if after.stack:
            wanted["the stack"] = (bottom, words(*after.stack))
        # Only the calls the claim names get a stub, so another one traps.
        stubs = [{"module": name.split(".")[0], "field": name.split(".")[1], "results": []}
                 for name in set(re.findall(r"call (\S+)", does))]
        answer = self.call("run_wasm_function", body={
            "artifact_id": module.artifact, "sha256": module.sha256, "confirm_offline_execution": True,
            "function_index": function, "imports": stubs,
            "memory_writes": [{"offset": at, "hex": data} for at, data in writes.items()],
            "memory_reads": [{"offset": at, "length": len(data) // 2} for at, data in wanted.values()],
            "expect": {"memory": [{"read": index, "hex": data} for index, (_, data) in enumerate(wanted.values())]}})
        if answer["outcome"]["status"] != "returned":
            raise Rejected("run", f"the function ended with {answer['outcome']['status']}")
        wrong = [name for name, row in zip(wanted, answer["expectation"]["memory"]) if not row["match"]]
        if answer["import_calls_total"] != after.calls:
            wrong.append("the calls out")
        if wrong:
            raise Rejected("run", f"{' and '.join(wrong)} came out different")

    def walk(self, module: Module, program: str) -> dict:
        """Runs the captured program through the accepted notes and compares every step with the recording.

        This is the check no single claim can pass by luck: one wrong note takes the walk off the recorded order.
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
        result = {"steps": len(order), "agree": best[0], "stopped": best[1]}
        if best[1] is None:
            row = self.notes(module)[module.dispatcher]
            note = parse(row["analyst_comment"])
            note.update(status="accepted", review=f"the captured program follows all {len(order)} recorded steps")
            self.write(module, [entry(module.dispatcher, row["analyst_comment"], compose(note))])
        return result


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
    finished, died = threading.Event(), []

    def guarded(role, act) -> None:
        try:
            with role:
                act(role)
        except Died:
            died.append(role.name)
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
    while any(thread.is_alive() for thread in team) or died:
        # At once and not at the end: every other worker may be waiting for what the dead one had claimed.
        while died:
            board.count("workers that died")
            lead.take_back(module, died.pop())
            team.append(hire(len(team) + 1))
        time.sleep(POLL)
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
    rows = lead.notes(module)
    right = expected_names(vm, changed)
    statuses = Counter(parse(rows.get(function, {}).get("analyst_comment")).get("status", "none") for function in right)
    return {"handlers": len(right), "named": sum(1 for f in right if rows.get(f, {}).get("analyst_name")),
            "right": sum(1 for f, name in right.items() if rows.get(f, {}).get("analyst_name") == name),
            "status": dict(statuses)}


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
    checks = Counter(row["check"] for row in board.rejected)
    expected = Counter(FAULTS[fault] for fault in board.made if FAULTS[fault])
    return result | {
        "faults_made": board.made, "rejected": dict(checks), "rejections": board.rejected, "faults_missed": dict(expected - checks), "right_claims_rejected": dict(checks - expected),
        "events": dict(board.events), "calls": sum(board.calls.values()), "calls_by_tool": dict(board.calls),
        "seconds": {"survey": round(surveyed - started, 2), "build_a": round(first - surveyed, 2),
                    "build_b": round(time.monotonic() - first, 2)},
        "partial": board.partial, "problems": board.problems,
    }


def holds(report: dict) -> bool:
    """Every handler named rightly in both builds, every fault found, nothing right rejected, the walk whole."""
    return (not report["problems"] and not report["faults_missed"] and not report["right_claims_rejected"]
            and report["walk"]["stopped"] is None
            and all(report[title]["right"] == report[title]["handlers"] for title in ("build_a", "build_b"))
            and set(report["build_a"]["status"]) <= {"accepted", "offline"}
            and set(report["build_b"]["status"]) <= {"accepted", "offline"})
