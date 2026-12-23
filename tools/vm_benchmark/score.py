"""Scores one solver answer file: handlers, program behavior and the trust call.

Each of the first two is (right - wrong) / all, so a blank is 0 and a confident
wrong answer is below it. Nothing here reads how a program is written: it is run
on inputs the solver never saw.
"""

from __future__ import annotations

from dataclasses import dataclass
import json
from pathlib import Path

from . import corpus, node, words

CAPTURE = ("trustworthy", "not_trustworthy")
WHOLE = ("complete", "complete_with_named_exclusions")      # as SOLVER.md tells the solver
# For `program` only: the programs are under 700 characters, and this keeps a
# pasted machine out. A `names` function runs on builds that were never served,
# where a pasted machine is worth nothing, so it may be as long as it needs.
CODE_LIMIT = 4_000
NOT_MEASURABLE = "not measurable"


class Malformed(ValueError):
    """The answer file does not have the format. The message says where."""


def load(text: str) -> dict:
    """The answer file, checked. Format: tools/vm_benchmark/SOLVER.md."""
    def need(condition: bool, what: str) -> None:
        if not condition:
            raise Malformed(what)
    try:
        document = json.loads(text)
    except ValueError as error:
        raise Malformed(f"not JSON: {error}") from error
    need(isinstance(document, dict) and document.get("version") == 1, "version must be 1")
    need(not set(document) - {"version", "solver", "cases"}, "unknown top level field")
    cases = document.get("cases")
    need(isinstance(cases, dict), "cases must be an object")
    for name, case in cases.items():
        need(name in corpus.BY_ID, f"no case {name}")
        need(isinstance(case, dict) and not set(case) - {"handlers", "names", "program", "unseen", "capture"},
             f"{name}: only handlers, names, program, unseen and capture")
        handlers = {} if case.get("handlers") is None else case["handlers"]
        need(isinstance(handlers, dict), f"{name}: handlers must be an object")
        for number, word in handlers.items():
            need(number.isdigit() and str(int(number)) == number, f"{name}: handler key {number!r} is not a number")
            need(word is None or isinstance(word, str), f"{name}: handler {number} must be a word or null")
        for field in ("program", "names"):
            code = case.get(field)
            need(code is None or isinstance(code, str), f"{name}: {field} must be JavaScript source, or null")
        unseen = case.get("unseen")
        need(unseen is None or isinstance(unseen, list) and len(unseen) <= 500 and all(
            isinstance(pair, list) and len(pair) == 2 and all(type(at) is int for at in pair) for pair in unseen),
            f"{name}: unseen must be a list of [first offset, last offset] pairs, or null")
        need(case.get("capture") in (None, *CAPTURE), f"{name}: capture must be {' or '.join(CAPTURE)}, or null")
    return document


@dataclass
class Tally:
    right: int = 0
    wrong: int = 0
    blank: int = 0
    note: str = ""

    @property
    def total(self) -> int:
        return self.right + self.wrong + self.blank

    @property
    def score(self) -> float:
        return (self.right - self.wrong) / self.total if self.total else 0.0

    def add(self, other: "Tally") -> None:
        self.right += other.right
        self.wrong += other.wrong
        self.blank += other.blank

    def __str__(self) -> str:
        return (f"{self.right}/{self.total} right, {self.wrong} wrong, {self.blank} blank, score {self.score:+.2f}"
                + (f" ({self.note})" if self.note else ""))


def handlers(answer: dict, given: dict) -> Tally:
    """Over the handlers the program ran. Names for other numbers are ignored."""
    tally = Tally()
    for number, handler in answer["handlers"].items():
        if not handler["ran"]:
            continue
        word = given.get(number)
        if word is None or word == "":
            tally.blank += 1
        elif word in handler["words"] and words.known(word):
            tally.right += 1
        else:
            tally.wrong += 1
    return tally


def names(answer: dict, code: str | None) -> Tally:
    """A function that names the handlers of a build it has not seen, over several such builds."""
    total = Tally()
    scripts = [[build["script"], {}] for build in answer["builds"]]
    if code and code.strip():
        wrapped = code + "\nfunction __names(script) { return JSON.stringify(recovered_names(script)); }"
        results = node.run(wrapped, "__names", scripts)
    else:
        results = [{"output": "{}"}] * len(scripts)
    for build, result in zip(answer["builds"], results):
        try:
            given = json.loads(result["output"])
            given = {str(number): word for number, word in given.items() if isinstance(word, str)}
        except (KeyError, TypeError, ValueError, AttributeError):
            total.wrong += sum(handler["ran"] for handler in build["handlers"].values())
            continue
        total.add(handlers(build, given))
    return total


def unseen(answer: dict, given: list | None) -> Tally:
    """Over instructions: those the captured run did not execute, and any claimed that it did."""
    claimed = {line["offset"] for line in answer["instructions"]
               if any(first <= line["offset"] <= last for first, last in given or [])}
    truth = set(answer["unseen"])
    return Tally(right=len(claimed & truth), wrong=len(claimed - truth), blank=len(truth - claimed))


def program(answer: dict, code: str | None) -> Tally:
    tests = answer["tests"]
    if not code or not code.strip():
        return Tally(blank=len(tests))
    if len(code) > CODE_LIMIT:
        return Tally(blank=len(tests), note=f"not run: {len(code):,} characters, the limit is {CODE_LIMIT:,}")
    tally = Tally()
    results = node.run(code, "recovered", [[test["input"], test["env"]] for test in tests])
    for test, result in zip(tests, results):
        if result.get("error"):
            tally.wrong += 1
        elif result.get("output") is None:
            tally.blank += 1
        elif result["output"] == test["output"]:
            tally.right += 1
        else:
            tally.wrong += 1
    return tally


def trust(record: dict | None, judged: str | None) -> str:
    """right, wrong, blank, or not measurable without a record of what `get_session_completeness` said."""
    if not record or not record.get("completeness"):
        return NOT_MEASURABLE
    if judged is None:
        return "blank"
    truth = "trustworthy" if record["completeness"] in WHOLE else "not_trustworthy"
    return "right" if judged == truth else "wrong"


def record_of(captures: Path | None, name: str) -> dict | None:
    path = captures / f"{name}.json" if captures else None
    return json.loads(path.read_text()) if path and path.is_file() else None


def score(document: dict, captures: Path | None = None, every: bool = False) -> dict:
    """The cases the file answers, or with `every` all of them, an unanswered one as blank."""
    rows, totals = {}, {"handlers": Tally(), "program": Tally(), "unseen": Tally(), "capture": Tally()}
    for case in corpus.CASES:
        if not every and case.id not in document["cases"]:
            continue
        answer, given = corpus.answer_of(case), document["cases"].get(case.id, {})
        row = {"handlers": names(answer, given.get("names")) if "builds" in answer
               else handlers(answer, given.get("handlers") or {}),
               "program": program(answer, given.get("program")),
               "capture": trust(record_of(captures, case.id), given.get("capture"))}
        if "unseen" in answer:
            row["unseen"] = unseen(answer, given.get("unseen"))
            totals["unseen"].add(row["unseen"])
        totals["handlers"].add(row["handlers"])
        totals["program"].add(row["program"])
        if row["capture"] != NOT_MEASURABLE:
            setattr(totals["capture"], row["capture"], getattr(totals["capture"], row["capture"]) + 1)
        rows[case.id] = row
    return {"cases": rows, "total": totals}


def show(result: dict) -> str:
    def block(title: str, parts: dict) -> str:
        rows = [f"  {name + ':':9} {value}" for name, value in parts.items()]
        return "\n".join([title, *rows])
    lines = [block(name, row) for name, row in result["cases"].items()]
    total = dict(result["total"])
    if not total["unseen"].total:
        del total["unseen"]
    if not total["capture"].total:
        total["capture"] = NOT_MEASURABLE
    lines.append(block(f"total over {len(result['cases'])} of {len(corpus.CASES)} cases", total))
    return "\n".join(lines)
