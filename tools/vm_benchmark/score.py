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
CODE_LIMIT = 4_000          # the programs are under 700; this keeps a pasted machine out
NOT_MEASURABLE = "not measurable yet"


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
        need(isinstance(case, dict) and not set(case) - {"handlers", "program", "capture"},
             f"{name}: only handlers, program and capture")
        handlers = {} if case.get("handlers") is None else case["handlers"]
        need(isinstance(handlers, dict), f"{name}: handlers must be an object")
        for number, word in handlers.items():
            need(number.isdigit() and str(int(number)) == number, f"{name}: handler key {number!r} is not a number")
            need(word is None or isinstance(word, str), f"{name}: handler {number} must be a word or null")
        program = case.get("program")
        need(program is None or isinstance(program, str) and len(program) <= CODE_LIMIT,
             f"{name}: program must be JavaScript source of at most {CODE_LIMIT} characters, or null")
        need(case.get("capture") in (None, *CAPTURE), f"{name}: capture must be {' or '.join(CAPTURE)}, or null")
    return document


@dataclass
class Tally:
    right: int = 0
    wrong: int = 0
    blank: int = 0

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
        return f"{self.right}/{self.total} right, {self.wrong} wrong, {self.blank} blank, score {self.score:+.2f}"


def handlers(answer: dict, given: dict) -> Tally:
    """Over the handlers the program ran. Names for other numbers are ignored."""
    tally = Tally()
    for number, handler in answer["handlers"].items():
        if not handler["ran"]:
            continue
        word = given.get(number)
        if word is None or word == "":
            tally.blank += 1
        elif word in handler["words"] and word in words.VOCABULARY:
            tally.right += 1
        else:
            tally.wrong += 1
    return tally


def program(answer: dict, code: str | None) -> Tally:
    tests = answer["tests"]
    if not code or not code.strip():
        return Tally(blank=len(tests))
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
    """right, wrong, blank, or not measurable when the browser could not record."""
    if not record or not record.get("recorder"):
        return NOT_MEASURABLE
    if judged is None:
        return "blank"
    truth = "trustworthy" if record.get("verdict") == "complete" else "not_trustworthy"
    return "right" if judged == truth else "wrong"


def record_of(captures: Path | None, name: str) -> dict | None:
    path = captures / f"{name}.json" if captures else None
    return json.loads(path.read_text()) if path and path.is_file() else None


def score(document: dict, captures: Path | None = None, every: bool = False) -> dict:
    """The cases the file answers, or with `every` all of them, an unanswered one as blank."""
    rows, totals = {}, {"handlers": Tally(), "program": Tally(), "capture": Tally()}
    for case in corpus.CASES:
        if not every and case.id not in document["cases"]:
            continue
        answer, given = corpus.answer_of(case), document["cases"].get(case.id, {})
        row = {"handlers": handlers(answer, given.get("handlers") or {}),
               "program": program(answer, given.get("program")),
               "capture": trust(record_of(captures, case.id), given.get("capture"))}
        totals["handlers"].add(row["handlers"])
        totals["program"].add(row["program"])
        if row["capture"] != NOT_MEASURABLE:
            setattr(totals["capture"], row["capture"], getattr(totals["capture"], row["capture"]) + 1)
        rows[case.id] = row
    return {"cases": rows, "total": totals}


def show(result: dict) -> str:
    lines = [f"{name}\n  handlers: {row['handlers']}\n  program:  {row['program']}\n  capture:  {row['capture']}"
             for name, row in result["cases"].items()]
    total = result["total"]
    lines.append(f"total over {len(result['cases'])} of {len(corpus.CASES)} cases\n  handlers: {total['handlers']}\n  program:  {total['program']}\n  capture:  "
                 + (str(total["capture"]) if total["capture"].total else NOT_MEASURABLE))
    return "\n".join(lines)
