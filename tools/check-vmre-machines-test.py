#!/usr/bin/env python3
"""Checks of how tools/vmre.py takes a JavaScript machine apart, lays an order over captured numbers and runs a machine again.

Each page here is a small machine written for this file. Its order comes from running the same program in Python, and a
stand-in answers as the backend does. No browser and no backend runs.
"""

from __future__ import annotations

from collections import Counter
import contextlib
import hashlib
import io
from pathlib import Path
import random
import re
import tempfile
import unittest
from unittest import mock

from vmre_kit import jssamples, machine, place, rerun, scripts, verbs
from vmre_kit.javascript import Script
from vmre_kit.mcp import Refused
from vmre_kit.session import Row, Session

# The machine: `n` is a counter and `sum` what it works out. 21 is an operation that the program never uses.
BODIES = {3: "m.n = m.next();", 5: "m.sum += m.n;", 7: "m.n--;", 8: "m.sum *= m.next();", 11: "const to = m.next(); if (m.n) m.pc = to;",
          12: "m.out.push(m.sum);", 20: "m.on = false;", 21: "m.sum = -m.sum;"}
SIZES = {3: 2, 8: 2, 11: 2}
PROGRAM = [3, 9, 5, 8, 2, 12, 7, 5, 5, 8, 7, 12,
           3, 4, 5, 8, 3, 7, 11, 14, 12, 3, 2, 5, 5, 7, 8, 9, 11, 23, 12, 3, 1, 11, 37, 5, 12, 20]
RAN = Counter()         # how often each opcode runs, filled in below
LISTED = f"const code = [{', '.join(map(str, PROGRAM))}];\n"


def order(program: list[int] = PROGRAM) -> list[int]:
    """The opcodes in the order the machine runs them."""
    pc, n, out = 0, 0, []
    while True:
        code = program[pc]
        out.append(code)
        operand, pc = program[pc + 1] if SIZES.get(code) else 0, pc + SIZES.get(code, 1)
        if code == 3:
            n = operand
        elif code == 7:
            n -= 1
        elif code == 11 and n:
            pc = operand
        elif code == 20:
            return out


RAN.update(order())


def captured(act) -> str:
    text = io.StringIO()
    with contextlib.redirect_stdout(text):
        act()
    return text.getvalue()


class Page:
    """A session with one recorded JavaScript machine, answered as the backend answers.

    `steps` holds where the chosen code of each step stands in the script: the start of a function for a call, or a
    place inside an arm for a branch. A branch may also give a name: `at:N` for code without a place, `js:N` for the function
    that ran. `calls` says which functions a handler calls each time it runs: how often each, or
    in order. `functions` maps the starts of all functions the recording names to their numbers."""

    def __init__(self, script: str, steps: list[int] = (), form: str = "call", other: list[tuple] = (), events: list = (),
                 calls: dict | None = None, whole: bool = True):
        self.script, self.form, self.whole, self.calls, self.events = script, form, whole, calls or {}, list(events)
        self.steps, self.asked = list(steps), []
        self.reasons, self.records = [], "steps_and_inputs"
        self.artifacts = [("1", "javascript", script.encode()), *other]
        self.ends = dict(Script(script).functions())
        self.numbers = {start: index for index, start in enumerate(sorted(self.ends), 2)}
        self.tools = {name for name in dir(self) if name.startswith(("get_", "list_"))}

    def call(self, tool: str, /, **arguments):
        self.asked.append(tool)
        return getattr(self, tool)(**arguments)

    @staticmethod
    def _page(key: str, rows: list) -> dict:
        return {key: rows, "query": {"limited": False, "budget_exhausted": False, "next_after": None}}

    def get_artifacts(self, kind=None, **_):
        return self._page("artifacts", [
            {"artifact_id": name, "kind": what, "byte_size": len(data), "sha256": hashlib.sha256(data).hexdigest(), "url": "http://127.0.0.1/a.js"}
            for name, what, data in self.artifacts if kind in (None, what)])

    def get_artifact_text(self, artifact_id, encoding, offset, length):
        data = next(data for name, _, data in self.artifacts if name == artifact_id)[offset:offset + length]
        return {"text": data.hex() if encoding == "hex" else data.decode(), "next_offset": None}

    def get_events(self, type="", **_):
        return self._page("events", [event for event in self.events if event["type"] in type.split(",")])

    def get_requests(self, **_):
        return {"requests": [], "matching": 0, "through": 0, "index": {"complete": True}, "facets": {"domains": []}}

    def get_session_summary(self):
        return {"events": {"by_type": [{"type": name, "count": str(count)} for name, count in
                                       Counter(event["type"] for event in self.events).items()], "named_gaps": []}}

    def list_recording_streams(self):
        verdict = {"whole": self.whole and not self.reasons, "records": self.records}
        return {"recorded": bool(self.steps), "streams": [{"stream": 1, "verdict": verdict}] if self.steps else [],
                "recording": {"verdict": "complete" if verdict["whole"] else "not_complete", "reasons": self.reasons}}

    def _function(self, start: int) -> dict:
        return {"kind": "js", "id": self.numbers[start], "script_id": 1, "source_start": start, "source_end": self.ends[start]}

    def _handler(self, at: int | str) -> str:
        return at if isinstance(at, str) else f"js:{self.numbers[at]}" if self.form == "call" else f"at:{at}"

    def _row(self, at: int | str) -> dict:
        if self.form == "call" or str(at).startswith("js:"):
            return {"function": self._function(at if self.form == "call" else next(
                start for start, number in self.numbers.items() if at == f"js:{number}"))}
        return {"source_position": None, "source_unavailable": "V8 keeps no source position for the code at this place"} \
            if isinstance(at, str) else {"source_position": at}

    @property
    def runner(self) -> int:
        return self.script.index("(m) { while")

    def get_recording_dispatchers(self, stream, id=None, cursor="0", limit="20", **_):
        index = {"complete": True, "error": None}
        if id is None:
            counts = Counter(self.steps)
            return {"complete": self.whole, "index": index | {"complete": self.whole}, "dispatchers": [{
                "function": {**self._function(self.runner), "text_location": {"sha256": hashlib.sha256(self.script.encode()).hexdigest()}},
                "offset": 9, "source_position": self.script.index("m.next()", self.runner), "executions": len(self.steps),
                "handler_count": len(counts), "form": self.form, "score": 1, "handlers_truncated": False, "handlers": [
                    {"handler": self._handler(at), "count": count, **self._row(at)} for at, count in counts.items()]}]}
        first, last = int(cursor), int(cursor) + int(limit)
        return {"index": index, "sequence": {
            "choices": [{"handler": self._handler(at), "depth": 1, "step": step} for step, at in enumerate(self.steps[first:last], first)],
            "exhausted": last >= len(self.steps), "index_complete": self.whole, "next_cursor": str(last)}}

    def get_recording_functions(self, id, **_):
        start = next(start for start, number in self.numbers.items() if number == int(id))
        return {"summary": {"function": self._function(start), "entered": self.steps.count(start), "callees": [
            {"function": self._function(callee), "count": times * self.steps.count(start)}
            for callee, times in Counter(self.calls.get(start, {})).items()]}}

    def get_recording_steps(self, stream, detail, limit, from_step, skip="0"):
        # Each handler calls its functions in order, and each of those calls one of its own that is no operand.
        def item(depth: int, caller: int, callee: int | None = None) -> dict:
            return {"kind": "return" if callee is None else "call", "depth": depth, "function": self._function(caller),
                    "callee": None if callee is None else self._function(callee)}
        start, items = self.steps[int(from_step)], []
        items.append(item(1, self.runner, start))
        for callee in self.calls.get(start, ()):
            items += [item(2, start, callee), item(3, callee, start), item(2, start), item(1, callee)]
        items.append(item(0, start))
        page = items[int(skip):int(skip) + 5]       # a page is short, so an answer needs several
        return {"items": page, "at_end": False, "next": {"step": int(from_step), "skip": int(skip) + 5}}


def run(page: Page, verb, **options) -> tuple[Session, str, str]:
    """One verb on a page: the session, what it printed and what it wrote."""
    with tempfile.TemporaryDirectory() as folder:
        session, out = Session(page), Path(folder, "out.txt")
        text = captured(lambda: verb(session, verbs.Options(Path(folder), out=out, **options)))
        return session, text, out.read_text() if out.is_file() else ""


RUNNER = "function run(m) { while (m.on) { %s } }\n"


def table(script: str = LISTED) -> tuple[str, dict[int, int]]:
    """A script whose handlers are the functions of an object, and where each starts."""
    text = script + "const ops = {\n" + "".join(f"  {code}: function (m) {{ {body} }},\n" for code, body in BODIES.items()) + "};\n" \
        + RUNNER % "ops[m.next()](m);"
    return text, {code: text.index(f"(m) {{ {body} }}") for code, body in BODIES.items()}


class Recorded(unittest.TestCase):
    def check_program(self, page: Page, program: str = "code") -> tuple[str, str]:
        """The whole program stands in the answer, and nothing is missing."""
        session, text, written = run(page, verbs.program)
        self.assertEqual(session.missing, [])
        steps = len(order())
        self.assertIn(f"{steps} steps in 1 runs, from recording, all of them", text)
        self.assertIn(f"  steps 1 to {steps} of {steps} stand at ", text)
        self.assertIn(f"the program is the {len(PROGRAM)} numbers at line 1 column 14 of script artifact 1", text)
        self.assertIn("a jump goes to the operand itself", text)
        self.assertIn("  never chosen: 35-36\n", text)
        self.assertRegex(text, r"\n +18 +11  .*  14  -> 14 or 20  x4\n")
        self.assertRegex(text, r"\n +33 +11  .*  37  -> 37  x1\n")
        self.assertRegex(text, r"\n +35 +5  .*  never chosen\n")
        self.assertNotIn("guest_adapter", text)
        return text, written

    def test_functions_of_a_table(self) -> None:
        text, at = table()
        page = Page(text, [at[code] for code in order()])
        session, said, written = run(page, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn(f"{len(BODIES)} handler functions, {len(BODIES) - 1} chosen, 1 never chosen", said)
        self.assertIn("it chooses with `ops[m.next()](m)`", said)
        self.assertRegex(written, rf"opcode 5 \| js:\d+, line 4 column \d+ \| {RAN[5]}x\n")
        self.assertRegex(written, r"opcode 21 \| function, line 10 column \d+ \| never chosen\n")
        self.assertIn("m.sum = -m.sum;", written)
        self.check_program(page)
        session, said, written = run(page, verbs.trace)
        self.assertEqual([int(line.split("\t")[0]) for line in written.splitlines() if line[0] != "#"], order())

    def test_a_switch_with_shared_cases_and_a_default(self) -> None:
        arms = "".join(f"case {code}: {body} break; " if code != 5 else f"case 6: case 5: {body} break; "
                       for code, body in BODIES.items() if code != 20)
        text = LISTED + RUNNER % f"switch (m.next()) {{ {arms}default: {BODIES[20]} }}"
        where = {code: text.index(body) for code, body in BODIES.items()}
        page = Page(text, [where[code] for code in order()], "branch")
        session, said, written = run(page, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn(f"{len(BODIES)} arms, {len(BODIES) - 1} chosen, 1 never chosen", said)
        self.assertRegex(written, rf"opcode 5-6 \| `case 6, case 5`, line 2 column \d+ \| {RAN[5]}x\n")
        self.assertRegex(written, r"opcode 20 \| `default`, line 2 column \d+ \| 1x\n")
        self.assertRegex(written, r"opcode 21 \| `case 21`, line 2 column \d+ \| never chosen\n")
        text, _ = self.check_program(page)
        self.assertRegex(text, r"\n +37 +20  `default`, line 2 column \d+  x1\n")

    def test_an_if_ladder(self) -> None:
        arms = " else ".join(f"if (op === {code}) {{ {body} }}" for code, body in BODIES.items())
        text = LISTED + RUNNER % f"const op = m.next(); {arms}"
        page = Page(text, [text.index(BODIES[code]) for code in order()], "branch")
        session, said, written = run(page, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn(f"{len(BODIES)} arms, {len(BODIES) - 1} chosen, 1 never chosen", said)
        self.assertRegex(written, r"opcode 21 \| `op === 21`, line 2 column \d+ \| never chosen\n")
        self.check_program(page)

    def test_numbers_that_the_source_does_not_say_are_learned_from_what_handlers_call(self) -> None:
        # Each handler stands beside a number that is not its opcode, and reads its operands through `m.next`.
        text = LISTED + "const m = { next: function () { return code[m.pc++]; } };\n" + "".join(
            f"add({code ^ 90}, function (m) {{ {body} }});\n" for code, body in BODIES.items()) + RUNNER % "ops[m.next()](m);"
        at = {code: text.index(f"(m) {{ {body} }}") for code, body in BODIES.items()}
        reader = text.index("() { return")
        page = Page(text, [at[code] for code in order()], calls={at[code]: {reader: 1} for code in SIZES})
        said, _ = self.check_program(page)
        self.assertIn("which number selects which handler was found by this, not read in the code", said)
        _, _, written = run(page, verbs.handlers)
        self.assertRegex(written, rf"opcode 8 \| js:\d+, line \d+ column \d+ \| {RAN[8]}x\n")
        self.assertNotRegex(written, r"opcode (\d+, )*(82|79)")
        self.assertRegex(written, r"== js:\d+ next, line 2 column \d+ ==\ncalled by ")
        _, _, written = run(page, verbs.trace)
        self.assertEqual([int(line.split("\t")[0]) for line in written.splitlines() if line[0] != "#"], order())

    def bytes_program(self, known: bool = False) -> tuple[str, bytes, list[int], dict[int, int], dict[int, list[int]]]:
        """A machine that reads its program by the byte and by the 4-byte number: its script, its program, the order it runs in,
        where each handler starts, and what each calls. Two instructions are 5 bytes long: four registers, or one number.
        `known` puts the handlers into a table by their opcodes."""
        load, swap, push, back, add, end = 0x10, 0x2B, 0x07, 0x44, 0x09, 0x60
        reads = {load: "m.r[m.byte()] = m.word();", swap: "m.swap(m.byte(), m.byte(), m.byte(), m.byte());", push: "m.s.push(m.word());",
                 back: "const r = m.byte(), to = m.word(); if (m.r[r]--) m.pc = m.at + to;", add: "m.r[m.byte()] += m.r[m.byte()];",
                 end: "m.on = false;"}
        widths = {code: [{"byte": 1, "word": 4}[name] for name in re.findall(r"m\.(byte|word)\(", body)] for code, body in reads.items()}
        listed = [(load, 165, 3), (push, 1009), (swap, 225, 164, 125, 164), (add, 4, 68), (load, 164, -16), (swap, 4, 5, 6, 7), (push, 12),
                  (add, 164, 165), (add, 9, 8), (push, 131), (load, 7, 65), (load, 8, 66), (add, 7, 8), (swap, 9, 9, 8, 7), (swap, 1, 2, 3, 4),
                  (push, 5), (push, 6), (swap, 2, 2, 3, 3), (load, 3, 9), (add, 3, 2), (push, 77), (back, 165, -94), (add, 1, 2), (end,)]
        program, places = b"", []
        for code, *operands in listed:
            places.append(len(program))
            program += bytes([code]) + b"".join((value & (1 << 8 * width) - 1).to_bytes(width, "big")
                                                for width, value in zip(widths[code], operands))
        rounds = [code for code, *_ in listed]
        steps = rounds[:22] + rounds[1:22] * 3 + rounds[22:]
        assert places[21] - 94 == places[1]
        text = "const m = { byte: function () { return code[m.pc++]; }, word: function () { return view.getInt32(m.pc += 4); } };\n" \
            + ("const ops = {\n" + "".join(f"  {code}: function (m) {{ {body} }},\n" for code, body in reads.items()) + "};\n" if known else
               "".join(f"add({code ^ 90}, function (m) {{ {body} }});\n" for code, body in reads.items())) + RUNNER % "ops[m.next()](m);"
        readers = {1: text.index("() { return code"), 4: text.index("() { return view")}
        starts = {code: text.index(f"(m) {{ {body} }}") for code, body in reads.items()}
        return text, program, steps, starts, {starts[code]: [readers[width] for width in widths[code]] for code in reads}

    def test_operands_are_what_the_handler_reads(self) -> None:
        text, program, steps, starts, calls = self.bytes_program()
        page = Page(text, [starts[code] for code in steps], other=[("9", "bytecode_buffer", program)], calls=calls)
        session, said, _ = run(page, verbs.program)
        self.assertEqual(session.missing, [])
        self.assertIn("the instruction's own position + the 4-byte big-endian operand", said)
        for line in (r"0 +16  js:\d+  165 3  x1", r"6 +7  js:\d+  1009  x4", r"11 +43  js:\d+  225 164 125 164  x4",
                     r"16 +9  js:\d+  4 68  x4", r"19 +16  js:\d+  164 4294967280 \(signed -16\)  x4",
                     r"100 +68  js:\d+  165 -94  -> 6 or 106  x4"):
            self.assertRegex(said, rf"\n +{line}\n")
        self.assertNotIn("bytes`", said)

    def test_operands_whose_widths_are_not_known_are_bytes(self) -> None:
        # The order of a narrow and a wide operand comes from the recording, and here it does not say it.
        text, program, steps, starts, calls = self.bytes_program()
        page = Page(text, [starts[code] for code in steps], other=[("9", "bytecode_buffer", program)], calls=calls)
        page.get_recording_steps = mock.Mock(side_effect=Refused("get_recording_steps", "error", "the steps were not kept"))
        session, said, _ = run(page, verbs.program)
        self.assertIn("in which order js:", session.missing[0])
        self.assertRegex(said, r"\n +0 +16  js:\d+  bytes 165 0 0 0 3  x1\n")
        self.assertRegex(said, r"\n +11 +43  js:\d+  225 164 125 164  x4\n")
        self.assertIn("`bytes` stands before operands whose widths are not known", said)

    def test_a_program_whose_handlers_call_no_reader_says_no_widths(self) -> None:
        text, program, steps, starts, _ = self.bytes_program(known=True)
        page = Page(text, [starts[code] for code in steps], other=[("9", "bytecode_buffer", program)])
        _, said, _ = run(page, verbs.program)
        self.assertRegex(said, r"\n +11 +43  js:\d+  bytes 225 164 125 164  x4\n")
        self.assertRegex(said, r"\n +100 +68  js:\d+  165 -94  -> 6 or 106  x4\n")

    def test_a_program_in_an_encoded_text_or_a_buffer_is_found(self) -> None:
        text, at = table(f'const code = decode("{bytes(PROGRAM).hex()}");\n')
        steps = [at[code] for code in order()]
        session, said, _ = run(Page(text, steps), verbs.program)
        self.assertIn(f"the program is the {len(PROGRAM)} bytes in the text at line 1 column 21 of script artifact 1", said)
        text, at = table("")
        noise = [("5", "bytecode_buffer", b""), ("6", "bytecode_buffer", bytes(64)), ("7", "bytecode_buffer", bytes(65_536)),
                 ("8", "bytecode_buffer", b"\0asm\1\0\0\0"), ("9", "bytecode_buffer", bytes(PROGRAM))]
        session, said, _ = run(Page(text, [at[code] for code in order()], other=noise), verbs.program)
        self.assertEqual(session.missing, [])
        self.assertIn(f"the program is artifact 9, a saved buffer of {len(PROGRAM)} bytes", said)
        self.assertIn("saved buffers that are no program: 5 (0 bytes, empty), 6 (64 bytes, only zeros), 7 (65536 bytes, "
                      "the size of a whole Wasm memory), 8 (8 bytes, a Wasm module)", said)
        self.assertNotIn("bytecode artifact 7", said)

    def test_bytes_after_the_last_instruction_that_ran_may_be_code(self) -> None:
        text, at = table("")
        unrun = bytes([5, 5, 20])       # three instructions that this input never reached
        session, said, written = run(Page(text, [at[code] for code in order()], other=[("9", "bytecode_buffer", bytes(PROGRAM) + unrun)]),
                                     verbs.program)
        self.assertEqual(session.missing, [])
        self.assertRegex(said, r"\n +37 +20  js:\d+  perhaps 5  x1\n")
        self.assertIn("how long it is was not seen, so they may be no part of it", said)
        self.assertIn("outside these instructions: 0 units before them and 2 after them, where more of the program may stand that did not run", said)
        self.assertIn("also holds bytes outside these instructions, such as constants, names or code after the last one that ran", said)
        self.assertRegex(written, rf"\n +{len(PROGRAM) + 1}  05 14 ")

    def test_what_is_missing_is_said_with_the_next_command(self) -> None:
        text, at = table("")
        steps = [at[code] for code in order()]
        session, said, _ = run(Page(text, steps), verbs.program)
        self.assertEqual(session.missing, ["the program's operands: no captured numbers were there to try: no saved buffer, number "
                                           "list or encoded text"])
        self.assertIn("next: the handlers' code, which `handlers` writes, shows which variable holds the program", said)
        self.assertNotIn("guest_adapter", said)
        text, at = table()
        session, said, _ = run(Page(text, [at[code] for code in order()], whole=False), verbs.program)
        self.assertIn("NOT all of them", said)
        self.assertTrue(any("raise --steps" in line for line in session.missing), session.missing)
        self.assertTrue(any("the index is still being built; run this again, or raise --wait" in line for line in session.missing))
        session, _, _ = run(Page(text, [at[code] for code in order()][:4]), verbs.program)
        self.assertIn("too few to tell which captured numbers it came from", session.missing[-1])

    def test_a_recording_that_is_not_proven_whole_gives_no_whole_order(self) -> None:
        text, at = table()
        page = Page(text, [at[code] for code in order()])
        page.reasons = ["stream 1: the renderer went away before its last chunk"]
        session, said, written = run(page, verbs.handlers)
        self.assertIn("whether the recording is whole: stream 1: the renderer went away before its last chunk", session.missing)
        self.assertNotIn("never chosen", said + written)
        page = Page(text, [at[code] for code in order()])
        page.records = "inputs_only"
        session, said, _ = run(page, verbs.scan)
        self.assertIn("the steps of 1 streams: they were recorded light", session.missing[0])
        self.assertNotIn("get_recording_dispatchers", page.asked)
        self.assertIn("next: replay the recording offline", said)
        self.assertNotIn("complete_recording", said)

    def test_an_index_that_is_still_built_is_waited_for(self) -> None:
        text, at = table()
        page = Page(text, [at[code] for code in order()])
        whole, asked = page.get_recording_dispatchers, []

        def growing(**arguments):
            asked.append(arguments)
            page.whole = len(asked) > 2
            return whole(**arguments)
        page.get_recording_dispatchers = growing
        session = Session(page)
        session.wait = 60
        with mock.patch.object(machine.time, "sleep"):
            self.assertTrue(machine.sites(session)[0].whole)
        self.assertEqual((len(asked), session.missing), (3, []))

    def test_a_ranking_too_large_for_one_answer_is_asked_for_smaller(self) -> None:
        text, at = table()
        page = Page(text, [at[code] for code in order()])
        whole, asked = page.get_recording_dispatchers, []

        def narrow(**arguments):
            asked.append(arguments["limit"])
            if int(arguments["limit"]) > 5:
                raise Refused("get_recording_dispatchers", "oversized", "too large")
            return whole(**arguments)
        page.get_recording_dispatchers = narrow
        session = Session(page)
        self.assertEqual(len(machine.sites(session)), 1)
        self.assertEqual((asked, session.missing), (["20", "10", "5"], []))

    def test_a_long_handler_is_printed_whole_and_a_long_function_in_it_is_measured(self) -> None:
        own, inner = "m.sum += m.n; " * 30, "helped(); " * 40
        handler = f"function(m) {{ function help() {{ {inner}}} {own}}}"
        text = f"const T = [{handler}];"
        shown = Script(text).excerpt(text.index("function(m)"), text.index("];"))
        self.assertIn(own, shown)
        self.assertNotIn("helped()", shown)
        self.assertIn("characters of code", shown)

    def test_a_machine_without_one_dispatcher_is_called_a_part(self) -> None:
        text, at = table()
        page = Page(text, [at[code] for code in order()])
        found = machine.sites(Session(page))
        inside = [machine.Site(**{**vars(found[0]), "function": 5, "offset": 4, "source_range": (at[5], page.ends[at[5]])})]
        self.assertEqual(scripts._chained(found[0], found), [])
        self.assertEqual(scripts._chained(found[0], found + inside), inside)


class Untaken(unittest.TestCase):
    """Steps that no `case` takes, and steps whose case the recording does not say. Neither may count for another case."""

    def page(self, body: str, places: list[str]) -> Page:
        """A machine whose loop holds `body`, and which goes on at each of `places` in turn: a name, or a text of the loop."""
        text = RUNNER % body
        return Page(text, [at if re.fullmatch(r"(at|js):\d+", at) else text.index(at) for at in places], "branch")

    def trace(self, page: Page) -> tuple[list[str], str, list[str]]:
        session, said, written = run(page, verbs.trace)
        return [line.split("\t")[0] for line in written.splitlines() if line[0] != "#"], said, session.missing

    def test_a_default_first_in_the_middle_and_last(self) -> None:
        for arms in ("default: rest(); break; case 1: one(); break; case 2: two();", "case 1: one(); break; default: rest(); break; case 2: two();",
                     "case 1: one(); break; case 2: two(); break; default: rest();"):
            page = self.page(f"switch (m.next()) {{ {arms} }}", ["one()", "rest()", "two()", "rest()"])
            order, said, missing = self.trace(page)
            self.assertEqual((order, missing), (["1", "-", "2", "-"], []))
            self.assertIn("the whole recorded order", said)
            _, _, written = run(page, verbs.handlers)
            self.assertRegex(written, r"`default`, line 1 column \d+ \| 2x\n")

    def test_labels_that_are_worked_out_when_the_switch_runs(self) -> None:
        # The choice begins where the first label is worked out, which is no statement of its own.
        page = self.page("switch (op) { case m.next(): one(); break; case name(2): two(); break; case ALL.three: three(); break; default: rest(); }",
                         ["two()", "rest()", "one()", "two()"])
        order, said, missing = self.trace(page)
        self.assertEqual((order, missing), (["-"] * 4, []))
        self.assertIn("the whole recorded order", said)
        session, said, written = run(page, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn("4 arms, 3 chosen, 1 never chosen", said)
        self.assertIn("it chooses with `switch (op)`\n", said)
        for label, times in (("case m.next()", "1x"), ("case name(2)", "2x"), ("default", "1x"), ("case ALL.three", "never chosen")):
            self.assertRegex(written, re.escape(f"`{label}`") + rf", line 1 column \d+ \| {times}\n")

    def test_a_ladder_whose_values_are_worked_out_when_it_runs(self) -> None:
        body = ("const op = m.next(); if (op === name(1)) { one(); } else if (name(2) === op) { two(); } else if (op === ALL.three) { three(); } "
                "after(); if (m.on && op === name(4)) { four(); }")
        page = self.page(body, ["two()", "after()", "one()", "two()"])
        order, said, missing = self.trace(page)
        self.assertEqual((order, missing), (["-"] * 4, []))
        self.assertIn("the whole recorded order", said)
        _, said, written = run(page, verbs.handlers)
        self.assertIn("4 arms, 3 chosen, 1 never chosen", said)
        for test, times in (("`name(2) === op`", "2x"), ("`op === name(1)`", "1x"), ("no branch", "1x"), ("`op === ALL.three`", "never chosen")):
            self.assertRegex(written, re.escape(test) + rf", line 1 column \d+ \| {times}\n")
        self.assertNotIn("opcode", written)

    def test_a_switch_that_was_not_read_as_one_place_is_not_whole(self) -> None:
        body = "switch (m.next()) { case 1: one(); break; case 2: two(); break; case 3: three(); }"
        for own in (False, True):
            page = self.page(body, ["one()", "two()", "one()"])
            read = page.get_recording_dispatchers

            def split(read=read, own=own, **arguments):
                found = read(**arguments)
                for row in found.get("dispatchers", []):
                    found |= {"complete": False, "incomplete": "js:9 is in parts"}
                    row |= {"incomplete": "this is one part"} if own else {}
                return found
            page.get_recording_dispatchers = split
            _, said, missing = self.trace(page)
            # Another function in parts takes nothing from the counts of this one.
            self.assertIn("NOT the whole order: this is one part" if own else "the whole recorded order", said)
            self.assertEqual(missing, ["part of stream 1: js:9 is in parts"] + ["some of the order: this is one part"] * own)
            _, _, written = run(page, verbs.handlers)
            self.assertEqual("| never chosen\n" in written, not own, written)

    def test_a_step_no_case_takes_goes_on_after_the_switch(self) -> None:
        # The outer switch holds the inner one, so its `case 0` is no way that the inner one can go.
        inner = "switch (m.next()) { case 1: one(); break; case 2: two(); }"
        page = self.page(f"switch (m.phase) {{ case 0: {inner} after(); break; case 1: other(); }}", ["one()", "after()", "two()"])
        order, _, missing = self.trace(page)
        self.assertEqual((order, missing), (["1", "-", "2"], []))
        _, said, written = run(page, verbs.handlers)
        self.assertIn("3 arms, 3 chosen", said)
        self.assertRegex(written, r"no case, line 1 column \d+ \| 1x\n")
        self.assertIn("the code goes on here when no case takes the value", written)
        self.assertNotIn("other()", written)

    def test_an_empty_case_and_no_case_are_not_told_apart(self) -> None:
        page = self.page("switch (m.next()) { case 1: one(); break; case 2: two(); break; case 3: } after();", ["one()", "after()", "two()"])
        order, _, _ = self.trace(page)
        self.assertEqual(order, ["1", "3/other", "2"])
        _, _, written = run(page, verbs.handlers)
        self.assertRegex(written, r"opcode 3 \| `case 3` or no case, line 1 column \d+ \| 1x\n")
        self.assertIn("the recording does not tell them apart", written)
        self.assertNotIn("| never chosen", written)
        # With a `default` only the empty case comes here.
        page = self.page("switch (m.next()) { case 1: one(); break; default: rest(); break; case 3: } after();", ["one()", "after()", "rest()"])
        self.assertEqual(self.trace(page)[0], ["1", "3", "-"])

    def test_a_step_without_a_place_is_given_to_no_case(self) -> None:
        body = "switch (m.next()) { case 1: one(); break; case 2: two(); break; case 3: three(); }"
        for lost, why in (("at:7", "V8 keeps no source position for the code at this place"),
                          ("js:2", "the recording names the function that ran, not the case that called it")):
            page = self.page(body, ["one()", lost, "two()", lost])
            _, said, missing = self.trace(page)
            self.assertEqual(missing, [f"what some choices ran: 2 choices could not be given to a case: {why}"])
            self.assertIn(f"every choice is here, but 2 choices could not be given to a case: {why}", said)
            self.assertNotIn("the whole recorded order", said)
            session, said, written = run(page, verbs.handlers)
            self.assertEqual(session.missing, missing)
            self.assertRegex(written, r"`case 3`, line 1 column \d+ \| not known to be chosen\n")
            self.assertNotIn("never chosen", said + written)


class Armed(unittest.TestCase):
    """The same machine at an armed site, with no recording."""

    def events(self, text: str, anchor: int, shape: int, handlers: dict | None = None, skip: int = -1) -> list[dict]:
        digest, out = hashlib.sha256(text.encode("utf-16-le")).digest(), []
        for number, code in enumerate(order()):
            start, end = handlers[code] if handlers else (0, 0)
            head = jssamples.LAYOUT.pack(4, 0, shape, 1, 0, 8 if handlers else 0, 0, anchor, 0, code, 0, start, end, 1, 0, number, digest, 0, 0)
            if number != skip:
                out.append({"type": "js_dispatch_observation", "payload": head.ljust(128, b"\0").hex(), "session_id": "7", "process_id": 1,
                            "thread_id": 1, "frame_id": 1, "sequence_number": str(number + 1)})
        return out

    def test_a_table_and_a_switch(self) -> None:
        text, at = table()
        ends = dict(Script(text).functions())
        events = self.events(text, text.index("ops[m.next()]"), 2, {code: (start, ends[start]) for code, start in at.items()})
        session, said, written = run(Page(text, events=events), verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn(f"from samples: {len(BODIES)} handler functions, {len(BODIES) - 1} chosen, 1 never chosen", said)
        session, said, _ = run(Page(text, events=events), verbs.program)
        self.assertEqual(session.missing, [])
        self.assertIn("  never chosen: 35-36\n", said)
        arms = "".join(f"case {code}: {body} break; " for code, body in BODIES.items())
        text = LISTED + RUNNER % f"switch (m.next()) {{ {arms}}}"
        session, said, _ = run(Page(text, events=self.events(text, text.index("switch"), 1)), verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn(f"{len(BODIES)} arms, {len(BODIES) - 1} chosen, 1 never chosen", said)

    def test_a_sampled_value_that_no_case_names(self) -> None:
        rest = "".join(f"case {code}: {body} break; " for code, body in BODIES.items() if code not in (5, 20))
        for five, missing in (("case 5", []), ("case ADD", ["what some choices ran: "
                                                           f"{RAN[5] + 1} choices could not be given to a case: the source does not say what "
                                                           "`case ADD` stands for"])):
            text = LISTED + RUNNER % f"switch (m.next()) {{ {rest}{five}: {BODIES[5]} break; default: {BODIES[20]} }}"
            page = Page(text, events=self.events(text, text.index("switch"), 1))
            session, said, written = run(page, verbs.handlers)
            self.assertEqual(session.missing, missing)
            self.assertRegex(written, r"`case 21`, line 2 column \d+ \| " + ("not known to be chosen" if missing else "never chosen") + r"\n")
            self.assertRegex(written, r"`default`, line 2 column \d+ \| " + ("not known to be chosen" if missing else "1x") + r"\n")
            _, said, _ = run(page, verbs.trace)
            self.assertEqual("the whole order: no sample was lost" in said, not missing)

    def test_a_lost_record_is_said(self) -> None:
        text, at = table()
        events = self.events(text, text.index("ops[m.next()]"), 2, {code: (start, start + 9) for code, start in at.items()}, skip=5)
        session, said, _ = run(Page(text, events=events), verbs.trace)
        self.assertIn("NOT the whole order: 1 records lost; a complete_recording keeps every choice", said)
        self.assertTrue(session.missing)


class Placed(unittest.TestCase):
    def fit(self, program: list[int], steps: list[int], numbers: list[int] | None = None) -> list[place.Fit]:
        known = {code: code for code in BODIES}
        return place.fit(steps, [1] * len(steps), [place.Buffer("it", program if numbers is None else numbers, False)], known)

    def test_other_numbers_give_no_program(self) -> None:
        rng = random.Random(4)
        for _ in range(20):
            self.assertEqual(self.fit([], order(), [rng.choice(list(BODIES)) for _ in range(200)]), [])

    def test_a_program_that_ran_before_is_kept_apart(self) -> None:
        before = [5, 5, 12, 5, 7, 12, 12, 20]
        fits = self.fit(PROGRAM, before + order())
        self.assertEqual([(one.first, one.end) for one in fits], [(len(before), len(before) + len(order()))])

    def test_a_loop_that_repeats_stays_where_it_ran(self) -> None:
        # The code after the loop looks like the loop, so a step placed there would hide that it never ran.
        round_of = [5, 7, 12, 8, 3, 7, 12, 5]
        program = [3, 60, *round_of, 11, 2, *round_of, 3, 1, 11, 33, *round_of, 5, 20]
        fits = self.fit(program, order(program))
        self.assertEqual(len(fits), 1)
        self.assertEqual({place for place in fits[0].positions if 24 <= place < 32}, set())
        self.assertEqual(len(fits[0].positions), len(order(program)))

    def test_a_key_in_the_jumps_is_found(self) -> None:
        program = list(PROGRAM)
        for at in (19, 29, 34):
            program[at] ^= 0x94D
        fits = self.fit(program, order())
        self.assertEqual(str(fits[0].jumps), "the operand XOR 2381")

    def straight(self, instructions: list[tuple], skipped: range = range(0)) -> tuple[place.Fit, list[int]]:
        """The fit of a program whose instructions all run once, in order, but for the skipped ones; and where each stands."""
        program = [unit for one in instructions for unit in one]
        starts = [sum(map(len, instructions[:at])) for at in range(len(instructions))]
        ran = [at for at in range(len(instructions)) if at not in skipped]
        known = {one[0]: one[0] for one in instructions}
        fits = place.fit([instructions[at][0] for at in ran], [1] * len(ran), [place.Buffer("it", program, False)], known)
        self.assertEqual([one.positions for one in fits], [[starts[at] for at in ran]])
        return fits[0], starts

    def test_a_machine_without_jumps_gets_none(self) -> None:
        numbers = [(value,) for value in (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 55, 1, 77, 3, 55)]
        # 40 and 41 run once, and what follows them happens to be how long they are.
        operands = [*numbers[:9], (40, 3, 90), *numbers[4:12], (41, 3, 91), *numbers[:12]]
        for instructions in (numbers, operands):
            with self.subTest(instructions):
                fit, starts = self.straight(instructions)
                self.assertIsNone(fit.jumps)
                self.assertEqual([(line.position, line.size, line.sure) for line in place.listing(fit)],
                                 [(start, len(one), True) for start, one in zip(starts, instructions)])

    def test_a_lone_jump_over_code_is_one(self) -> None:
        numbers = [(value,) for value in range(1, 13)]
        instructions = [*numbers, *numbers[4:8], (40, 23), *numbers[1:6], *numbers[6:]]
        fit, starts = self.straight(instructions, range(17, 22))
        self.assertEqual(str(fit.jumps), "the operand itself")
        self.assertEqual([(line.position, line.size, line.count) for line in place.listing(fit)],
                         [(start, len(one), int(not 17 <= at < 22)) for at, (start, one) in enumerate(zip(starts, instructions))])


class RunAgain(unittest.TestCase):
    def test_how_a_machine_reads_its_words(self) -> None:
        lines = ["i32.store(32) = i32.load((i32.load(16) << 2) + 4096) ^ i32.load(20)", "i32.store(16) = i32.load(16) + 1", "return"]
        rows = [Row(10 * at, 10 * at + 10, "statement", line) for at, line in enumerate(lines)]
        how, after = rerun._read(rows, {32})
        self.assertEqual((how.counter, how.step, how.word, how.base, after), (16, 1, 32, 4096, 20))
        self.assertIsNone(rerun._read(rows, {36}))

    def test_what_the_page_gave_it_is_read_strictly(self) -> None:
        session = Session(Page("const words = [1, 2, 4294967295, 7];\nconst bytes = [9, 8, 7, 6];\n"))
        given = rerun.Inputs(writes=["4=1024", "0x10=-1"], texts=["256=ab"], words=["4096=1:1:15"], data=["8=1:2:15"])
        self.assertEqual(rerun._written(session, given), [
            (4, bytes([0, 4, 0, 0])), (16, b"\xff" * 4), (256, b"ab"), (4096, bytes([1, 0, 0, 0, 2, 0, 0, 0, 255, 255, 255, 255, 7, 0, 0, 0])),
            (8, bytes([9, 8, 7, 6]))])
        for wrong, said in ((rerun.Inputs(writes=["x=1"]), "--write takes ADDRESS"), (rerun.Inputs(words=["0=1"]), "holds several"),
                            (rerun.Inputs(words=["0=9"]), "no number list"), (rerun.Inputs(data=["0=1:1:15"]), "does not fit 1 bytes")):
            with self.assertRaisesRegex(ValueError, re.escape(said)):
                rerun._written(session, wrong)


if __name__ == "__main__":
    unittest.main()
