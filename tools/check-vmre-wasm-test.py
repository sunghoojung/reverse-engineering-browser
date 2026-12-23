#!/usr/bin/env python3
"""Checks of how tools/vmre.py reads a Wasm module: from the module's own bytes and from the fields of the answers, never
from sentences that are made for people. The modules are built here byte by byte, and a stand-in answers as the backend does.
No browser and no backend runs.
"""

from __future__ import annotations

import contextlib
import hashlib
import io
from pathlib import Path
import tempfile
import unittest

from vmre_kit import dispatch, machine, report, verbs, wasmcode
from vmre_kit.machine import Site
from vmre_kit.machines import Handler, Machine, Run, Step
from vmre_kit.session import Row, Session
from vmre_kit.wasmbytes import Import, Module, Segment, Unread


def leb(value: int) -> bytes:
    """A signed number in as many groups of seven bits as it needs. It reads the same as an unsigned one below 64."""
    out = bytearray()
    while True:
        low, value = value & 127, value >> 7
        if value in (0, -1) and bool(low & 64) == (value == -1):
            return bytes([*out, low])
        out.append(low | 128)


def count(value: int) -> bytes:
    out = bytearray()
    while value > 127:
        out.append(value & 127 | 128)
        value >>= 7
    return bytes([*out, value])


def name(text: str) -> bytes:
    return count(len(text.encode())) + text.encode()


def module(**sections: list[bytes]) -> bytes:
    """A module of these sections, each a list of its entries."""
    numbers = {"types": 1, "imports": 2, "tables": 4, "data": 11}
    out = b"\0asm\1\0\0\0" + b"\0" + count(6) + name("notes")[:6]       # a section that no reader needs
    for section, entries in sections.items():
        body = count(len(entries)) + b"".join(entries)
        out += bytes([numbers[section]]) + count(len(body)) + body
    return out


def at(address: int, data: bytes) -> bytes:
    """A data segment at an address."""
    return b"\0\x41" + leb(address) + b"\x0b" + count(len(data)) + data


TYPES = [b"\x60\x00\x00", b"\x60\x02\x7f\x7f\x01\x7e"]


class Page:
    """A session with one captured module. `lines` are the readable lines of each function as (kind, text)."""

    def __init__(self, data: bytes, names: dict | None = None, imported: int = 0, lines: dict | None = None,
                 callees: dict | None = None, elements: list = (), events: list = (), content: bool = True):
        self.data, self.names, self.imported, self.lines, self.callees = data, names or {}, imported, lines or {}, callees or {}
        self.elements, self.events, self.content = list(elements), list(events), content
        self.tools = {tool for tool in dir(self) if tool.startswith(("get_", "inspect_"))} - ({"get_artifact_text"} if not content else set())

    def call(self, tool: str, /, **arguments):
        return getattr(self, tool)(**arguments)

    def get_artifacts(self, kind=None, **_):
        rows = [{"artifact_id": "1", "kind": "wasm", "byte_size": len(self.data), "sha256": hashlib.sha256(self.data).hexdigest()}]
        return {"artifacts": rows if kind in (None, "wasm") else [], "query": {"limited": False, "budget_exhausted": False, "next_after": None}}

    def get_artifact_text(self, artifact_id, encoding, offset, length):
        assert encoding == "hex"
        return {"text": self.data[offset:offset + length].hex(), "next_offset": None}

    def get_wasm_functions(self, artifact_id, **_):
        return {"names": list(self.names.items()), "imported_functions": self.imported, "window": {"next": None}}

    def get_wasm_annotations(self, **_):
        return {"rows": [], "next_after": None}

    def get_wasm_pseudocode(self, artifact_id, function, **_):
        lines = self.lines[function]
        return {"text": "\n".join(text for _, text in lines), "line_kinds": ["header", "statement", "open", "case", "close"],
                "lines": [[index, ["header", "statement", "open", "case", "close"].index(kind), 0, [[index, index + 1]]]
                          for index, (kind, _) in enumerate(lines)],
                "callees": [[number, called, 1] for number, called in self.callees.get(function, [])],
                "window": {"next_line_offset": None}}

    def inspect_wasm(self, sections, **_):
        return {"rows": self.elements if sections == "element" else [], "row_window": {"next_offset": None}}

    def get_events(self, **_):
        return {"events": self.events, "query": {"limited": False, "budget_exhausted": False, "next_after": None}}

    def list_recording_streams(self):
        return {"recorded": False, "streams": []}

    def get_session_summary(self):
        return {"events": {"named_gaps": [{"reason": "native_wasm_dispatch_function_budget_incomplete"}]}}

    def get_wasm_identification(self, artifact_id, row_limit):
        return {"summary": {"toolchains": self.toolchains}}

    toolchains = ()


def opened(data: bytes) -> Module:
    return Module(len(data), lambda start, length: data[start:start + length])


class Bytes(unittest.TestCase):
    """The sections of a module, from its bytes."""

    def test_every_data_segment(self) -> None:
        # One byte is a segment like any other. A reader of sentences missed it, as people write "1 byte" and "2 bytes".
        data = module(data=[at(64, b"\7"), at(70_000, b"ab"), b"\x01" + count(3) + b"xyz", b"\0\x23\0\x0b" + count(1) + b"g",
                            b"\0\x41" + leb(-16) + b"\x0b" + count(1) + b"h"])
        found = opened(data).data()
        self.assertEqual([(one.address, one.size) for one in found], [(64, 1), (70_000, 2), (None, 3), (None, 1), (0xFFFFFFF0, 1)])
        self.assertEqual([data[one.place:one.place + one.size] for one in found], [b"\7", b"ab", b"xyz", b"g", b"h"])
        self.assertIsInstance(found[0], Segment)

    def test_tables_and_imports(self) -> None:
        found = opened(module(
            types=TYPES, tables=[b"\x70\x00\x05", b"\x40\x00\x70\x01\x02\x09\xd0\x70\x0b"],
            imports=[name("env") + name("a: (b)") + b"\0\1", name("env") + name("table") + b"\1\x70\0\1",
                     name("env") + name("memory") + b"\2\0\1", name("m") + name("now") + b"\0\0"]))
        # An imported table comes first, and its size is the page's.
        self.assertEqual(found.tables(), {1: 5, 2: 2})
        self.assertEqual(found.imports(), [Import("env", "a: (b)", ["i64"]), Import("m", "now", [])])

    def test_what_cannot_be_read_is_not_absent(self) -> None:
        whole = module(types=TYPES, data=[at(64, b"\7")])
        self.assertEqual(opened(module(types=TYPES)).data(), [])
        for broken in (Module(len(whole), lambda start, length: None), opened(whole[:-1]), opened(b"\0asm\2\0\0\0"),
                       opened(module(data=[b"\0\x99\x0b\0"]))):
            with self.assertRaises(Unread):
                broken.data()

    def test_a_module_is_read_in_blocks(self) -> None:
        data, asked = module(data=[at(0, bytes(100_000)), at(200_000, b"end")]), []

        def read_from(start: int, length: int) -> bytes:
            asked.append(start)
            return data[start:start + length]
        large = Module(len(data), read_from)
        last = large.data()[1]
        self.assertEqual(large.read(last.place, last.place + 3), b"end")
        self.assertEqual(asked, [0, 98_304])


class Answers(unittest.TestCase):
    """What the kit takes from the backend's answers."""

    def test_a_table_slot_that_nothing_fills_is_empty(self) -> None:
        items = [{"kind": "element_item", "table": 0, "slot": 0, "target_function_index": 7, "text": "anything"}]
        session = Session(Page(module(tables=[b"\x70\x00\x03"]), elements=items))
        self.assertEqual(session.elements("1"), ({0: {0: 7, 1: None, 2: None}}, 0))
        self.assertEqual(session.missing, [])

    def test_calls_come_from_the_list_of_callees_and_the_modules_names(self) -> None:
        # A name may look like anything. A call in the condition of an `if` is not in the list, so its name settles it.
        lines = {9: [("header", 'function f9 "run" (p1: i32) {'), ("statement", "l1 = f4(p1)"), ("statement", 'l2 = "op add(int)"(l1)'),
                     ("open", "if (lua_next(l2)) {"), ("statement", "i32.store(l1) = i32.load(8)"), ("close", "}")]}
        session = Session(Page(module(), {5: "op add(int)", 6: "lua_next", 9: "run"}, lines=lines,
                               callees={9: [(4, "f4"), (5, '"op add(int)"')]}))
        rows = session.read_code("1", 9)
        self.assertEqual([row.calls for row in rows], [(), (4,), (5,), (6,), (), ()])

    def test_imported_functions_have_the_names_of_the_imports(self) -> None:
        data = module(types=TYPES, imports=[name("env") + name("now") + b"\0\1"])
        session = Session(Page(data, {3: "main"}, imported=1))
        self.assertEqual(session.names("1"), {0: "env.now", 3: "main"})

    def test_a_sampling_gap_without_its_reason_is_no_whole_order(self) -> None:
        # Below content access a gap's record says that it is one, and no more.
        gap = {"type": "gap", "session_id": "1", "process_id": 2, "sequence_number": "3", "payload": {"omitted": "content"}}
        site = Site("0" * 64, "1", 9, 100, 1, 1, "samples", False)
        found = dispatch.samples(Session(Page(module(), events=[gap], content=False)), site)
        self.assertEqual(found.lines, ["GAP: native_wasm_dispatch, reason withheld"])
        self.assertIn("reason withheld x1", found.holes(site))


    def test_the_likeliest_interpreter_has_many_arms_and_not_many_numbers(self) -> None:
        # A lexer chooses by the character: 100 numbers and two arms. The interpreter has an arm for each of its 40.
        lexer, interpreter = (b"\x0e" + count(len(arms) - 1) + bytes(arms) for arms in ([0] * 60 + [1] * 41, range(41)))
        data = module() + lexer + interpreter
        at_byte = {5: data.index(lexer), 7: data.index(interpreter)}

        def sample(function: int, selector: int, time: int) -> dict:
            return {"type": "wasm_dispatch_observation", "artifact_id": "1", "monotonic_time_ns": str(time), "wasm_observation": {
                "status": "decoded", "function_index": function, "module_byte_offset": at_byte[function], "selector": selector,
                "table_count": {5: 100, 7: 40}[function], "sample_index": time}}
        events = [sample(5, number, number) for number in range(64)] + [sample(7, 100 + number % 10, 100 + number) for number in range(57)]
        events += [sample(7, number, 200 + number) for number in range(9)]
        found = machine.sites(Session(Page(data, events=events)))
        self.assertEqual([(site.function, site.executions, site.handlers, site.entries) for site in found], [(7, 66, 10, 40), (5, 64, 2, 100)])
        # Below content access only the numbers are there to go by.
        self.assertEqual(machine.sites(Session(Page(data, events=events, content=False)))[0].handlers, 64)

    def test_trace_shows_the_opcode_where_the_slot_is_another_number(self) -> None:
        site = machine.Site("0" * 64, "1", 9, 100, 3, 2, "recording", True)
        built = Machine(site, [Handler("at:7", "code at 7", "", [10], [11]), Handler("at:9", "code at 9", "", [80], [81, 90])],
                        [Run("stream 1", [Step("at:7", 0, 10), Step("at:9", 0, 80), Step("at:7", 0, 10)])], "arms")
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            report.trace(Session(Page(module())), built, Path(folder) / "t", 100)
            written = (Path(folder) / "t").read_text().splitlines()
        self.assertEqual(written[1:], ["# slot<tab>opcode<tab>arm", "# stream 1", "10\t11\tat:7", "80\t81, 90\tat:9", "10\t11\tat:7"])

    def test_what_built_the_module_is_named(self) -> None:
        page = Page(module(), {0: "env_a_b", **{number: f"lua_{number}" for number in range(1, 5)}, 9: "main"}, imported=1)
        for toolchains, said in ((["Emscripten"], "  artifact 1 was built with Emscripten; names of its functions: lua_* (x4)\n"),
                                 ([], "  nothing in artifact 1 says what built it; names of its functions: lua_* (x4)\n")):
            page.toolchains = toolchains
            with contextlib.redirect_stdout(io.StringIO()) as out:
                verbs._built_with(Session(page), "1")
            self.assertEqual(out.getvalue(), said)


class OpcodeInCode(unittest.TestCase):
    """What the readable code of a dispatcher says of the program's number."""

    def field(self, lines: list[str], slots: set, segments: list[bytes] = ()) -> wasmcode.Field | str:
        rows = [Row(10 * index, 10 * index + 10, "statement", line) for index, line in enumerate(lines[:-1])]
        rows += [Row(100, 100, "open", lines[-1]), *(Row(100, 100, "case", f"case {slot}: br L1") for slot in slots)]
        return wasmcode.opcode_field(rows, 100, slots, wasmcode.Memory(Session(Page(module(data=list(segments)))), "1"))

    TABLED = ["l3 = p1 + 4", "switch (i32.load((((p1 = i32.load(l3)) & 127) << 2) + 11936) - 2) {"]

    def test_a_table_in_the_modules_data(self) -> None:
        # The table's second number stands in a segment of one byte: compilers leave zeros out.
        table = b"".join(value.to_bytes(4, "little") for value in [2] + [9] * 125)
        found = self.field(self.TABLED, {0, 1, 2}, [at(11936, b"\4\0\0\0"), at(11940, b"\3"), at(11944, table)])
        self.assertEqual((found.width, found.shift, found.mask, found.names, found.table), (4, 0, 127, {"p1"}, True))
        self.assertEqual({number: found.slots[number] for number in range(4)}, {0: 2, 1: 1, 2: 0, 3: wasmcode.DEFAULT})

    def test_one_byte_and_a_shifted_number(self) -> None:
        found = self.field(["l2 = i32.load8_u(l1)", "switch (l2 - 4) {"], {0, 1})
        self.assertEqual((found.width, found.mask, found.slots[4], found.slots[5], found.slots[6]), (1, 255, 0, 1, wasmcode.DEFAULT))

    def test_a_table_the_page_made_is_not_guessed(self) -> None:
        self.assertIn("so the page makes it as it runs", self.field(self.TABLED, {0}, [at(64, b"\2")]))
        placed = b"\0\x23\0\x0b" + count(4) + b"\4\0\0\0"
        self.assertIn("the page decides where some of the module's data goes", self.field(self.TABLED, {0}, [placed]))

    def test_the_bit_fields_a_handler_takes(self) -> None:
        self.assertEqual(wasmcode.operands("l2 = l4 + ((p1 >>> 7) & 255)\nl3 = (p1 >>> 15) - 65535\np1 = 0\nl5 = p1 & 3", {"p1"}),
                         [(7, 8, 0), (15, 17, 65535)])

    def test_every_number_of_a_case_that_is_printed_cut(self) -> None:
        # The table stands at byte 8 of these bytes. Its slots 1 to 40 leave one block, slot 0 another.
        table = b"\x0e" + count(41) + b"\0" + b"\1" * 40 + b"\2"
        data = module() + table
        offset = len(data) - len(table)
        lines = [("open", "block L1..L3 {"), ("open", "switch (l1) {"), ("case", "case 0: br L3"),
                 ("case", "case 1, 2, 3, ... (+37 cases): br L2"), ("case", "default: br L1"), ("close", "}"), ("close", "} // L3"),
                 ("statement", "l2 = 1"), ("statement", "return"), ("close", "} // L2"), ("statement", "l2 = 2"),
                 ("statement", "return"), ("close", "} // L1")]
        rows = [Row(offset, offset, kind, text) for kind, text in lines]
        found = wasmcode.switch(rows, offset, opened(data))
        self.assertEqual([arm.slots for arm in found.arms], [[0], list(range(1, 41)), [wasmcode.DEFAULT]])
        self.assertEqual([arm.piece.text for arm in found.arms[:2]], ["l2 = 1\nreturn", "l2 = 2\nreturn"])


if __name__ == "__main__":
    unittest.main()
