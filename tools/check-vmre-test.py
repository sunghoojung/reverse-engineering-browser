#!/usr/bin/env python3
"""Checks of tools/vmre.py on owned modules: every verb, two permission levels, losses and what it refuses.

A private backend serves a session of the owned machine in agent_swarm/owned_vm.py.
Dispatch samples and the page's Console come from stand-ins here, because only a
browser writes them. No browser runs.
"""

from __future__ import annotations

import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

from agent_swarm import owned_vm
from agent_swarm.backend import Backend
from vmre_kit import bytecode, machine, pagereads, programs, report, rerun, verbs
from vmre_kit.machines import Handler, Machine, Run, Step
from vmre_kit.mcp import TARGET, Refused
from vmre_kit.rerun import Inputs
from vmre_kit.session import NotAuthorized, Session

TOOL = Path(__file__).resolve().parent / "vmre.py"
BYTE_MACHINE = "10"     # the artifact ID write_session gives its first extra module
HEADER = """/* owned opcodes */
DEF(stop, 1, 0, 0, none)
DEF(push_word, 5, 0, 1, i32)
  DEF(back, 2, 1, 0, label8)
"""


def byte_machine() -> tuple[bytes, int]:
    """A module that reads one byte at a counter kept in its frame, and its br_table's offset.

    The frame is at 256, holds the program object at +24 and the counter at +32, and the object holds the
    address of its bytes at +20."""
    asm = owned_vm.wasmmod.Asm().const(256).lset(0)
    asm.lget(0).load(24).lset(3).lget(3).load(20).lset(1).lget(0).lget(1).store(32)
    asm.block().loop().block().block().lget(0).load(32).lset(1).lget(1).raw(0x2D, 0, 0).lset(2)
    asm.lget(0).lget(1).const(1).raw(0x6A).store(32).lget(2)
    at = len(asm.b)
    asm.br_table([0, 1], 3).end().br(1).end().br(0).end().end()
    module = owned_vm._module([bytes(asm.b)], [1], {"run": 1})
    return module, module.index(bytes(asm.b)) + at


# A recording of one thread that was read to its end and proven whole.
WHOLE = {"recorded": True, "recording": {"verdict": "complete", "reasons": []},
         "streams": [{"stream": 1, "verdict": {"whole": True, "records": "steps_and_inputs"}}]}


class Overlay:
    """A connection whose named tools are answered here. Everything else goes to `under`, if there is one.

    A tool that `under` also lists is asked there first, so a call the real input schema refuses fails the test
    and is not answered by the stand-in."""

    def __init__(self, answers: dict, under=None):
        self.answers, self.under, self.calls = answers, under, []
        self.tools = set(answers) | (under.tools if under else set())

    def call(self, tool: str, /, **arguments) -> dict:
        self.calls.append((tool, arguments))
        if tool in self.answers:
            if self.under and tool in self.under.tools:
                try:
                    self.under.call(tool, **arguments)
                except Refused as error:
                    if "input schema" in error.message:
                        raise AssertionError(f"{tool} {arguments}: {error.message}") from error
            return self.answers[tool](**arguments)
        return self.under.call(tool, **arguments)


def table_machine() -> bytes:
    """A dispatcher and three handlers in a table too long for one answer, with two empty slots at its end."""
    run = owned_vm.wasmmod.Asm().const(0).call_indirect()
    idle = bytes(owned_vm.wasmmod.Asm().const(0).const(1).store().b)
    return owned_vm._module([bytes(run.b), idle, idle, idle], [2 + slot % 3 for slot in range(3000)], {"run": 1}, 2)


def arm_machine() -> tuple[bytes, int]:
    """A `br_table` whose first arm calls one function, the second two and the third none; and its offset."""
    asm = owned_vm.wasmmod.Asm().block().loop().block().block().block().block()
    at = len(asm.lget(0).b)
    asm.br_table([0, 1, 2], 3).end().call(2).br(3).end().call(3).call(4).br(2).end().br(1).end().end().end()
    idle = bytes(owned_vm.wasmmod.Asm().const(0).const(1).store().b)
    module = owned_vm._module([bytes(asm.b), idle, idle, idle], [2], {"run": 1})
    return module, module.index(bytes(asm.b)) + at


def shared_machine() -> tuple[bytes, int]:
    """A `br_table` of five entries that lead to three places: two arms, and the end of the loop."""
    asm = owned_vm.wasmmod.Asm().block().loop().block().block()
    at = len(asm.lget(0).b)
    asm.br_table([0, 1, 0, 1], 3).end().call(2).br(1).end().call(3).br(0).end().end()
    idle = bytes(owned_vm.wasmmod.Asm().const(0).const(1).store().b)
    module = owned_vm._module([bytes(asm.b), idle, idle], [2], {"run": 1})
    return module, module.index(bytes(asm.b)) + at


def sealed_machine() -> tuple[bytes, int, list[int], list[int]]:
    """A machine that decrypts each word of its program as it runs: the module, where it chooses, the words as the
    page would hold them, and the functions it runs in order.

    [16] is the counter, [20] the running key, [24] the word that was read last, [28] says stop and [32] is the result."""
    asm, f = owned_vm.wasmmod.Asm, {"fetch": 2, "halt": 3, "add": 4, "double": 5}
    run = asm().loop().call(f["fetch"]).const(24).load()
    at = len(run.b)
    run.call_indirect().const(28).load().raw(0x45).br_if(0).end()
    fetch = asm().const(24).const(16).load().const(2).raw(0x74).load(64).const(20).load().raw(0x73).store()
    fetch.const(20).const(20).load().const(24).load().raw(0x6A).store().const(16).const(16).load().const(1).raw(0x6A).store()
    halt = asm().const(28).const(1).store()
    add = asm().call(f["fetch"]).const(32).const(32).load().const(24).load().raw(0x6A).store()
    double = asm().const(32).const(32).load().const(1).raw(0x74).store()
    module = owned_vm._module([bytes(one.b) for one in (run, fetch, halt, add, double)], [f["halt"], f["add"], f["double"]], {"run": 1})
    plain, key, words = [1, 5, 2, 1, 7, 2, 0, 1, 9], 0, []
    for word in plain:
        words.append(word ^ key)
        key += word
    return module, module.index(bytes(run.b)) + at, words, [f[name] for name in ("add", "double", "add", "double", "halt")]


def records(artifact: str, offset: int, chosen: list, indirect: bool = True):
    """A stand-in for get_events: samples of function 1, and what the sampler says it did not keep.

    `chosen` holds `(sample index, slot, function)`, "gap" for that record, or `("omitted", window, count)`."""
    stream = "indirect" if indirect else "dispatch"
    rows = []
    for sequence, item in enumerate(chosen, 1):
        row = {"session_id": "7", "process_id": 501, "sequence_number": str(sequence), "artifact_id": artifact,
               "monotonic_time_ns": str(sequence)}
        if item == "gap":
            row |= {"type": "gap", "artifact_id": "0",
                    "payload": f"native_wasm_{stream}_budget_incomplete".encode().hex()}
        elif item[0] == "omitted":
            row |= {"type": f"wasm_{stream}_overflow", "monotonic_time_ns": str(item[1]),
                    "wasm_overflow": {"kind": "omitted", "omitted_count": item[2]}}
        else:
            index, slot, function = item
            sample = {"status": "decoded", "function_index": 1, "module_byte_offset": offset, "sample_index": index}
            sample |= ({"slot": slot, "table_index": 0, "resolution": "resolved", "callee_function_index": function}
                       if indirect else {"selector": slot, "table_count": 3})
            row |= {"type": f"wasm_{stream}_observation", "wasm_observation": sample}
        rows.append(row)

    def answer(type="", **_):
        return {"events": [row for row in rows if row["type"] in type.split(",")],
                "query": {"limited": False, "budget_exhausted": False, "next_after": None}}
    return answer


def captured(act) -> str:
    text = io.StringIO()
    with contextlib.redirect_stdout(text):
        act()
    return text.getvalue()


class PageConsole:
    """The Console of a browser with one page open. A reload makes a new document, whose reads the armed script reports."""

    def __init__(self, origin: str = "http://127.0.0.1:1", goes: str | None = None, reads: list = (), recorded: list = (),
                 content: bool = True, supported: bool = True, dropped: int = 0, wrong: str = "", documents: int = 1,
                 pending: int = 2, pages: int = 1):
        self.pages = pages
        self.origin, self.goes, self.reads, self.recorded = origin, goes or origin, reads, recorded
        self.content, self.supported, self.dropped, self.wrong, self.documents = content, supported, dropped, wrong, documents
        self.tools = {name for name in dir(self) if name.startswith(("get_", "native_"))}
        self.asked, self.acted, self.armed, self.pending, self.output = [], [], None, pending, []

    def call(self, tool: str, /, **arguments):
        self.asked.append(tool)
        return getattr(self, tool)(**arguments)

    def get_session_context(self):
        return {"mcp_admission": {"content_reads": self.content}}

    def get_native_console(self):
        tops = [{"id": str(number * 2 + 1), "frame": "top", "origin": self.origin, "url": f"{self.origin}/{number}"} for number in range(self.pages)]
        return {"binding_id": "b", "document_start_supported": self.supported, "message": None if tops else "No page is open yet",
                "targets": [*tops, {"id": "2", "frame": "child", "origin": "http://127.0.0.1:2"}]}

    def _state(self, after: int = 0) -> dict:
        page = [row for row in self.output if int(row["sequence"]) > after]
        return {"document_start": {"status": "ok", "scripts": [{"script_id": "7"}] if self.armed else [], "pending_renderer_processes": self.pending,
                                   "output": {"records": page[:2], "more": len(page) > 2, "dropped": self.dropped}}}

    def native_console_action(self, body: dict):
        self.acted.append(body["action"])
        if body["action"] == "connect_live":
            assert (body["binding_id"], body["target_id"], body["confirm_live"]) == ("b", "1", True)
            return {"session_id": "s"}
        assert body["session_id"] == "s"
        if body["action"] == "arm_document_start":
            assert body["confirm_document_start"]
            [self.armed] = body["scripts"]
            return self._state()
        if body["action"] == "evaluate":
            assert "location.reload()" in body["source"] and not self.pending
            if self.goes == self.armed["origin"]:
                rows = [("6", "report", "[\"of another script\"]")]
                for number in range(self.documents):
                    rows.append(("7", "injected", ""))
                rows += [("7", "script_error", self.wrong)] if self.wrong else []
                rows += [("7", "report", json.dumps(read)) for read in self.reads]
                self.output = [{"sequence": str(at), "script_id": script, "record": record, "text": text, "document_id": str(at)}
                               for at, (script, record, text) in enumerate(rows, 1)]
        return {}

    def get_native_console_document_start(self, after_sequence: str):
        assert self.armed
        self.pending = max(self.pending - 1, 0)
        return self._state(int(after_sequence))

    def get_events(self, type: str, **_):
        assert type == "property_read"
        return {"events": [{"payload": name.encode().hex()} for name in self.recorded],
                "query": {"limited": False, "budget_exhausted": False, "next_after": None}}


class Pure(unittest.TestCase):
    def test_fold_keeps_every_step(self) -> None:
        steps = ["a"] + ["b", "c", "d", "e"] * 40 + ["f", "f"]
        self.assertEqual(bytecode.fold(steps), ["a", "[x40: b c d e]", "f", "f"])
        self.assertEqual(bytecode.fold(["b", "c", "d", "e"] * 2), ["b", "c", "d", "e"] * 2)

    def test_disassembly_says_where_it_stopped(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "opcodes.h")
            path.write_text(HEADER)
            table = bytecode.opcode_table(path)
            path.write_text("nothing")
            with self.assertRaises(ValueError):
                bytecode.opcode_table(path)
        self.assertEqual(bytecode.disassemble(bytes([1, 0xFE, 0xFF, 0xFF, 0xFF, 2, 0xFA, 0]), table),
                         (["    0  push_word -2", "    5  back -> 0", "    7  stop"], None))
        self.assertIn("not an opcode", bytecode.disassemble(bytes([0, 9]), table)[1])
        self.assertIn("past the end", bytecode.disassemble(bytes([1, 0]), table)[1])

    def test_a_session_of_other_machines_is_refused(self) -> None:
        def requests(**_):
            return {"facets": {"domains": [{"domain": "127.0.0.1:8080"}, {"domain": "unknown"},
                                           {"domain": "owned.example:443"}]}}
        session = Session(Overlay({"get_requests": requests}))
        with self.assertRaisesRegex(NotAuthorized, "owned.example:443"):
            verbs.run(session, "scan", verbs.Options(Path("unused")))
        self.assertEqual([tool for tool, _ in session.client.calls], ["get_requests"])
        Session(session.client, {"owned.example"}).check_scope()

    def test_scan_says_what_it_did_not_show(self) -> None:
        def requests(q="", offset="0", limit="50", **_):
            offset, limit = int(offset), int(limit)
            total = 5000 if q == "method:POST" else 0
            return {"facets": {"domains": []}, "matching": total, "through": 9, "index": {"complete": True}, "requests": [
                {"id": f"R{row}", "method": "POST", "path": f"/{row % 20}", "root": {"process_id": 1, "request_id": f"{row}"},
                 "members": [{"process_id": 1, "request_id": f"{row}"}, {"process_id": 2, "request_id": f"9{row}"}]}
                for row in range(offset, min(total, offset + limit))]}
        session = Session(Overlay({
            "get_requests": requests, "get_request_stack": lambda **_: {"frames": []},
            "get_artifacts": lambda **_: {"artifacts": [], "query": {"limited": False, "budget_exhausted": False}},
            "get_events": lambda **_: {"events": [], "query": {"limited": False, "budget_exhausted": False}},
            "get_session_summary": lambda **_: {"events": {"by_type": []}},
            "list_recording_streams": lambda **_: WHOLE,
            "get_recording_dispatchers": lambda **_: {"complete": False, "index": {"error": None}, "dispatchers": []}}))
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"), requests=300)))
        self.assertIn("5000 requests that send data; the first 300 are grouped here", text)
        self.assertIn("paths: 8 of 20 shown", text)
        self.assertIn("no interpreter: the recording shows no interpreter so far", text)
        self.assertIn("4700 of 5000 requests of method:POST: raise --requests", session.missing)
        self.assertIn("part of stream 1: the index is still being built; run this again, or raise --wait", session.missing)
        whole = Session(session.client)
        text = captured(lambda: verbs.scan(whole, verbs.Options(Path("unused"), requests=9000, rows=99)))
        self.assertIn("5000 requests that send data\n", text)
        self.assertNotIn("shown", text)

    def test_what_came_over_a_websocket_is_shown_and_tried_as_a_program(self) -> None:
        program = bytes(range(200)) * 3
        row = {"id": "S1:7:281474976710657", "path": "/live", "root": {"session_id": "1", "request_id": "281474976710657", "process_id": "7"},
               "members": [{"process_id": "300", "request_id": "12"}, {"process_id": "7", "request_id": "281474976710657"}],
               "socket": {"state": "still_open", "sent": {"messages": 1}, "received": {"messages": 2}}}
        held = [{"direction": "sent", "number": 0, "length": 5, "complete": True, "missing": None,
                 "preview": {"encoding": "utf-8", "text": "hello", "whole": True}},
                {"not_stored": {"sent": {"first": 1, "count": 0}, "received": {"first": 0, "count": 1}}, "missing": "disk_reserve"},
                {"direction": "received", "number": 1, "length": 600, "complete": True, "missing": None,
                 "preview": {"encoding": "hex", "text": program[:256].hex(), "whole": False}}]

        def messages(offset=0, limit=100, direction=None, **_):
            found = [one for one in held if direction in (None, one.get("direction"))][int(offset):][:int(limit)]
            return {"messages": found, "next_offset": None}

        def message(offset=0, **asked):
            self.assertEqual((asked["direction"], asked["number"], asked["process_id"]), ("received", 1, "7"))
            start = int(offset)
            return {"text": program[start:start + 400].hex(), "next_offset": 400 if start == 0 else None}

        def session(recorded: bool, rows: list) -> Session:
            return Session(Overlay({
                "get_requests": lambda **_: {"requests": rows, "connections": {"recorded": recorded}, "next_offset": None},
                "get_request_stack": lambda **asked: {"frames": [], "status": f"none_of_{asked['request_id']}"}, "get_websocket_messages": messages,
                "get_websocket_message": message}))
        text = captured(lambda: verbs._sockets(session(True, [row]), verbs.Options(Path("unused"))))
        self.assertIn("1 WebSockets\n  /live  still open: 1 sent, 2 received; request 281474976710657\n    from: none of 12\n", text)
        self.assertIn("sent 0, 5 bytes: hello", text)
        self.assertIn("messages that are not stored: disk_reserve", text)
        found = programs._received(session(True, [row]))
        self.assertEqual([bytes(one.values) for one in found], [program])
        self.assertIn("message 1 received over WebSocket 281474976710657", found[0].source)
        # An empty list is "none" only when the browser looked for them.
        self.assertEqual(captured(lambda: verbs._sockets(session(True, []), verbs.Options(Path("unused")))), "no WebSocket\n")
        self.assertIn("did not record them", captured(lambda: verbs._sockets(session(False, []), verbs.Options(Path("unused")))))

    def test_a_session_with_nothing_to_judge_by_says_what_it_looked_at(self) -> None:
        def page(key, rows):
            return lambda **_: {key: rows, "query": {"limited": False, "budget_exhausted": False}}
        artifacts = [{"artifact_id": "7", "kind": "dynamic_javascript", "byte_size": 90, "sha256": "a"},
                     {"artifact_id": "9", "kind": "bytecode_buffer", "byte_size": 270, "sha256": "b"}]
        session = Session(Overlay({
            "get_requests": lambda **_: {"facets": {"domains": []}, "matching": 0, "through": 9, "index": {"complete": True},
                                         "requests": []},
            "get_artifacts": lambda kind=None, **_: page("artifacts", [a for a in artifacts if kind in (None, a["kind"])])(),
            "get_events": page("events", []), "list_recording_streams": lambda **_: {"recorded": False, "streams": []},
            "get_session_summary": lambda **_: {"events": {"by_type": []}}}))
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"))))
        self.assertIn("interpreters not judged: there is nothing to judge by", text)
        self.assertNotIn("no interpreter", text)
        self.assertIn("could hold one: 1 dynamic_javascript, code compiled from a string; newest artifacts 7 (90 bytes)",
                      text)
        self.assertIn("1 bytecode_buffer, saved byte buffers", text)
        self.assertIn("0 JavaScript dispatch records", text)
        self.assertIn('start_live_session {"url": "...", "complete_recording": true}, cookbook recipe 34', text)
        self.assertEqual([line.split(":")[0] for line in session.missing], ["whether the page runs an interpreter"])

    def light(self, replays: list[dict], **ranking) -> tuple[Session, list[dict]]:
        """A session recorded light with these replays, whose dispatchers are read with the arguments that are returned."""
        asked: list[dict] = []

        def dispatchers(**arguments):
            asked.append(arguments)
            return {"complete": True, "index": {"error": None, "complete": True}, "dispatchers": [{
                "function": {"kind": "js", "id": 17, "source_start": 10, "source_end": 90}, "offset": 249, "form": "call",
                "executions": 763, "handler_count": 14, "handlers": []}], **ranking}
        verdict = {"whole": False, "records": "inputs_only", "verdict": "inputs_complete"}
        empty = {"query": {"limited": False, "budget_exhausted": False}}
        return Session(Overlay({
            "get_requests": lambda **_: {"facets": {"domains": []}, "matching": 0, "through": 9, "index": {"complete": True},
                                         "requests": []},
            "get_artifacts": lambda **_: {"artifacts": [], **empty}, "get_events": lambda **_: {"events": [], **empty},
            "get_session_summary": lambda **_: {"events": {"by_type": []}},
            "list_recording_streams": lambda **_: {
                "recorded": True, "recording": {"verdict": "inputs_complete", "reasons": []}, "replays": replays,
                "streams": [{"stream": 1, "verdict": verdict}]},
            "get_recording_dispatchers": dispatchers})), asked

    def test_a_light_recording_is_read_from_its_replay(self) -> None:
        def replay(number, verdict, stream=1):
            return {"number": number, "verdict": verdict, "recorded_stream": stream}
        session, asked = self.light([replay(1, "matched"), replay(2, "left"), replay(3, "matched"), replay(4, "failed"),
                                     replay(5, "matched", 9)])
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"))))
        self.assertEqual({(call["stream"], call["replay"]) for call in asked}, {("1", "3")})
        self.assertIn("stream 1 was recorded light: its steps are those of replay 3 (matched), not captured from the page",
                      text)
        self.assertIn("js:17 at bytecode 249 of script artifact (not stored): 763 steps, 14 handlers, from recording", text)
        self.assertNotIn("partial", text)
        self.assertEqual(session.missing, [])
        site = machine.sites(session)[0]
        self.assertEqual((site.stream["stream"], site.stream["replay"], session.light), ("1", "3", 0))

        # What a step calls is asked of that replay too: the light stream itself has no steps.
        steps: list[dict] = []

        def calls(**arguments):
            steps.append(arguments)
            return {"items": [{"kind": "call", "depth": 1, "callee": {"id": 5}}, {"kind": "call", "depth": 2, "callee": {"id": 6}}],
                    "next": None, "at_end": True}
        order = machine.call_order(Session(Overlay({"get_recording_steps": calls})), site.stream, 40, "js:5", {"js:6": 1})
        self.assertEqual((order, steps), (["js:6"], [
            {"stream": "1", "replay": "3", "detail": "call", "limit": "1000", "from_step": "40"}]))

        session, _ = self.light([replay(2, "left")], complete=False, incomplete="Only its steps before step 40 are proven.")
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"))))
        self.assertIn("replay 2 (left)", text)
        self.assertIn("from recording, partial", text)
        self.assertEqual(session.missing, ["part of stream 1: Only its steps before step 40 are proven."])

        session, asked = self.light([replay(4, "failed")])
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"))))
        self.assertEqual(asked, [])
        self.assertIn("the page was recorded light, which keeps no step, and no replay of it can be read", text)
        self.assertIn("tools/replay-recording.py --session", text)
        self.assertNotIn("complete_recording", text)

    def test_builds_without_a_module_says_so(self) -> None:
        session = Session(Overlay({"get_artifacts": lambda **_: {
            "artifacts": [], "query": {"limited": False, "budget_exhausted": False}}}))
        self.assertEqual(captured(lambda: verbs.builds(session, verbs.Options(Path("unused")))),
                         "no Wasm module was captured\n")

    def test_a_malformed_answer_is_an_error_and_no_traceback(self) -> None:
        spec = importlib.util.spec_from_file_location("vmre_tool", TOOL)
        tool = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tool)
        for answer in ({}, []):
            client = mock.MagicMock()
            client.__enter__.return_value = Overlay({"get_requests": lambda answer=answer, **_: answer})
            errors = io.StringIO()
            with mock.patch.object(tool, "Client", return_value=client), contextlib.redirect_stderr(errors), \
                    mock.patch.object(sys, "argv", ["vmre.py", "scan", "--base-url", "x", "--reb-api", str(TOOL)]):
                self.assertEqual(tool.main(), 2)
            self.assertIn("another shape than its contract", errors.getvalue())

    def inputs(self, console: PageConsole, named: set = frozenset(), **options) -> tuple[Session, str]:
        session = Session(console, set(named))
        given = {"seconds": 0, "confirm_page_code": True, **options}
        return session, captured(lambda: verbs.inputs(session, verbs.Options(Path("unused"), **given)))

    def test_inputs_never_acts_in_a_page_nobody_named(self) -> None:
        for origin, named in (("https://not-named.example", set()), ("null", {"null"}),
                              ("https://127.0.0.1@not-named.example", {"127.0.0.1"})):
            console = PageConsole(origin=origin)
            with self.assertRaisesRegex(NotAuthorized, "--authorized"):
                self.inputs(console, named)
            self.assertEqual(console.acted, [])
        # A page that goes elsewhere on its reload is not followed: the script is armed for the one origin.
        console = PageConsole(origin="https://named.example:8443", goes="https://not-named.example", pending=0)
        with mock.patch.object(pagereads, "READY", 0), self.assertRaisesRegex(verbs.Failed, "no new document of https://named.example:8443"):
            self.inputs(console, {"named.example"})
        self.assertEqual(console.armed, {"origin": "https://named.example:8443", "frame": "top", "source": pagereads.HOOK})
        self.assertEqual(console.acted[-2:], ["clear_document_start", "stop"])

    def test_inputs_needs_the_right_level_a_confirmation_and_a_browser_that_can(self) -> None:
        with self.assertRaisesRegex(verbs.Failed, "permission"):
            verbs.inputs(Session(Overlay({})), verbs.Options(Path("unused")))
        for console, options, said in ((PageConsole(content=False), {}, "--permission full"),
                                       (PageConsole(), {"confirm_page_code": False}, "--confirm-page-code"),
                                       (PageConsole(supported=False), {}, "\"document_start\": false"),
                                       (PageConsole(pages=0), {}, "the Console lists no page: No page is open yet"),
                                       (PageConsole(pages=2), {}, "several pages are open.*:1/0, http://127.0.0.1:1/1. Close the others")):
            with self.assertRaisesRegex(verbs.Failed, said):
                self.inputs(console, **options)
            self.assertEqual(console.acted, [])

    def test_inputs_sees_what_the_first_script_reads(self) -> None:
        reads = [["Navigator.hardwareConcurrency", "8"], ["Navigator.language", "en"], ["Navigator.language", "en"],
                 ["CanvasRenderingContext2D.measureText", "wide \u2014", "12px serif", 41.5]]
        console = PageConsole(reads=reads, recorded=["Navigator.hardwareConcurrency", "Navigator.language", "Screen.width"])
        session, text = self.inputs(console)
        self.assertEqual(console.acted, ["connect_live", "arm_document_start", "evaluate", "clear_document_start", "stop"])
        self.assertIn("4 reads, 3 different, first use first, from before the page's first script\n", text)
        self.assertIn('  x1 Navigator.hardwareConcurrency = "8"\n  x2 Navigator.language = "en"\n', text)
        self.assertIn('  x1 CanvasRenderingContext2D.measureText = ["wide \u2014", "12px serif", 41.5]\n', text)
        self.assertIn("without their values: Screen.width\n", text)
        self.assertEqual(session.missing, [])
        # The browser is asked for its documents once, before the reload: to ask while one goes can hold the Console for good.
        self.assertEqual(console.asked.count("get_native_console"), 1)
        self.assertGreater(console.asked.count("get_native_console_document_start"), 2)

    def test_inputs_never_shows_a_missed_read_as_none(self) -> None:
        session, text = self.inputs(PageConsole(recorded=["Navigator.hardwareConcurrency", "Navigator.hardwareConcurrency"]))
        self.assertIn("0 reads, 0 different", text)
        self.assertEqual([line.split(": the capture")[0] for line in session.missing], ["the values of Navigator.hardwareConcurrency"])
        for console, said in ((PageConsole(dropped=3), "3 reads: "), (PageConsole(wrong="ReferenceError"), "ReferenceError"),
                              (PageConsole(documents=2), "2 documents")):
            self.assertIn(said, self.inputs(console)[0].missing[0])
        session, _ = self.inputs(PageConsole())
        self.assertEqual(session.missing, [])


class OnASession(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.folder = tempfile.TemporaryDirectory(prefix="vmre-test-")
        cls.addClassCleanup(cls.folder.cleanup)
        root = Path(cls.folder.name)
        cls.builds = [owned_vm.build(), owned_vm.build(True)]
        module, cls.site = byte_machine()
        arms, cls.arm_site = arm_machine()
        shared, cls.shared_site = shared_machine()
        cls.sealed, cls.sealed_site, cls.sealed_words, cls.sealed_order = sealed_machine()
        cls.facts = owned_vm.write_session(root, cls.builds, [module, table_machine(), arms, shared, cls.sealed])
        cls.backend = Backend(root)
        cls.addClassCleanup(cls.backend.close)
        with cls.backend.client("--permission", "read-only") as client:
            cls.backend.wait_for_index(client)

    def tool(self, verb: str, *flags: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, str(TOOL), verb, "--base-url", self.backend.url, *flags],
                              capture_output=True, text=True, check=False, timeout=120)

    def test_scan_finds_the_dispatcher(self) -> None:
        done = self.tool("scan")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertRegex(done.stdout, rf"function {self.builds[0].run} at byte \d+ \(run\) of artifact 1: "
                                      rf"{self.facts['dispatches']} steps, {len(self.builds[0].handlers) - len(owned_vm.never_run())} handlers, from recording\n")

    def test_program_reads_what_the_level_allows(self) -> None:
        full = self.tool("program", "--permission", "full")
        self.assertEqual(full.returncode, 0, full.stdout + full.stderr)
        self.assertIn(f"{self.facts['dispatches']} steps in 1 runs, from recording, all of them", full.stdout)
        self.assertIn("[x", full.stdout)
        size = 4 * len(self.builds[0].program)
        self.assertIn(f"bytecode artifact 2: {size} bytes\n  "
                      + b"".join(word.to_bytes(4, "little") for word in self.builds[0].program[:8]).hex(" "), full.stdout)
        less = self.tool("program")
        self.assertIn(f"the program is artifact 2, a saved buffer of {size} bytes, as 4-byte words\n  steps 1 to "
                      f"{self.facts['dispatches']} of {self.facts['dispatches']} stand at", full.stdout)
        self.assertRegex(full.stdout, r"\n +10 +12  f\d+( op_\w+)?  4784  -> 172 or 12  x41\n")
        self.assertEqual(less.returncode, 3, less.stdout + less.stderr)
        self.assertIn("NOT READ: captured bytecode: this permission level does not list get_artifact_text", less.stdout)

    def test_a_cut_step_list_says_so(self) -> None:
        done = self.tool("program", "--steps", "100")
        self.assertIn("100 steps in 1 runs, from recording, NOT all of them", done.stdout)

    def test_builds_shows_and_then_copies_names(self) -> None:
        with self.backend.client("--allow-effects") as client:
            client.call("wasm_annotation_action", body={
                "action": "set_wasm_annotations", "sha256": self.builds[0].sha256,
                "entries": [{"function": self.builds[0].handlers["add"], "name": "op_add"}]})
        dry = self.tool("builds", "--permission", "auto")
        self.assertIn('would copy: {"comments": 0, "instruction_comments": 0, "names": 1}', dry.stdout)
        self.assertEqual(self.named_in_the_new_build(), [])
        self.assertEqual(self.tool("builds", "--permission", "read-only").returncode, 3)
        self.assertIn("  copied:", self.tool("builds", "--permission", "auto", "--carry").stdout)
        self.assertEqual(self.named_in_the_new_build(), [(self.builds[1].handlers["add"], "op_add")])

    def named_in_the_new_build(self) -> list[tuple[int, str]]:
        with self.backend.client("--permission", "read-only") as client:
            rows = client.call("get_wasm_annotations", artifact_id=owned_vm.MODULE_B)["rows"]
        return [(row["function"], row["analyst_name"]) for row in rows]

    def samples(self, **_) -> dict:
        rows = [{"artifact_id": BYTE_MACHINE, "monotonic_time_ns": str(1000 * index), "session_id": "7", "process_id": 501,
                 "sequence_number": str(index + 1), "type": "wasm_dispatch_observation", "wasm_observation": {
                     "status": "decoded", "function_index": 1, "module_byte_offset": self.site, "selector": index % 2,
                     "table_count": 200, "sample_index": index}} for index in range(9000)]
        return {"events": rows, "query": {"limited": False, "budget_exhausted": False, "next_after": None}}

    def recipe(self, level: str) -> tuple[Session, Path, str, str]:
        with tempfile.TemporaryDirectory() as folder, self.backend.client("--permission", level) as client:
            session = Session(Overlay({"get_events": self.samples}, client))
            options = verbs.Options(Path(folder))
            text = captured(lambda: verbs.recipe(session, options))
            files = list(Path(folder).iterdir())
            self.assertEqual(len(files), 1)
            return session, files[0], text, files[0].read_text()

    def test_the_stack_of_a_request_is_asked_for_as_the_schema_wants_it(self) -> None:
        with self.backend.client("--permission", "read-only") as client:
            for members, asked in (([9, 65154], 65154), ([65154, 9], 65154), ([9], 9)):
                overlay = Overlay({"get_request_stack": lambda **given: client.call("get_request_stack", **given)}, client)
                session = Session(overlay)
                text, _ = verbs._stack(session, {"id": "anything", "root": {"process_id": 9, "request_id": "4"}, "members": [
                    {"process_id": process, "request_id": "795657"} for process in members]})
                self.assertEqual((text, session.missing), ("not recorded", []))
                self.assertEqual(overlay.calls, [("get_request_stack", {"process_id": asked, "request_id": "795657"})])

    def test_call_indirect_samples_are_an_interpreter(self) -> None:
        def indirect(type="", **_):
            rows = [{"artifact_id": BYTE_MACHINE, "monotonic_time_ns": str(1000 * index), "session_id": "7", "process_id": 501,
                     "sequence_number": str(index + 1), "type": "wasm_indirect_observation", "wasm_observation": {
                         "status": "decoded", "function_index": 1, "module_byte_offset": self.site, "slot": 5 + index % 3,
                         "resolution": "resolved", "callee_function_index": index % 3, "sample_index": index}} for index in range(30)]
            rows = rows if "wasm_indirect_observation" in type.split(",") else []
            return {"events": rows, "query": {"limited": False, "budget_exhausted": False, "next_after": None}}
        with self.backend.client("--permission", "full") as client:
            session = Session(Overlay({"get_events": indirect}, client))
            options = verbs.Options(Path("unused"), function="1")
            scanned = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"), rows=99)))
            listed = captured(lambda: verbs.program(session, options))
            with self.assertRaisesRegex(verbs.Failed, "function 999"):
                verbs.program(session, verbs.Options(Path("unused"), function="999"))
        self.assertIn(f"function 1 at byte {self.site} (run) of artifact {BYTE_MACHINE}: 30 steps, 3 handlers, from samples, "
                      "by call_indirect\n", scanned)
        self.assertIn("table slots: f0 page.report=5; f1 run=6; f2=7", listed)
        self.assertIn("[x5: page.report run f2 page.report run f2]", listed)

    def test_recipe_reads_the_counter_and_the_program(self) -> None:
        _, path, text, written = self.recipe("full")
        document = json.loads(written)
        self.assertEqual(written, json.dumps(document, sort_keys=True, separators=(",", ":")))
        self.assertEqual(path.stem, document["module_sha256"])
        self.assertEqual((document["function_index"], document["dispatch_module_offset"]), (1, self.site))
        self.assertEqual(document["pc"]["local_index"], 1)
        self.assertEqual(document["bytecode"]["base"]["offsets"], [24, 20])
        self.assertEqual(document["bytecode"]["length"]["offsets"], [24, 24])
        self.assertIn("assumed, not read", text)

    def test_recipe_without_the_code_says_why(self) -> None:
        with self.assertRaisesRegex(verbs.Failed, "as far as this level can read"):
            self.recipe("auto")

    def on_samples(self, answer, verb, *flags: str) -> tuple[Session, str, str]:
        """One verb on the real backend with these dispatch samples, and the file it wrote."""
        with tempfile.TemporaryDirectory() as folder, self.backend.client(*(flags or ("--permission", "full"))) as client:
            session = Session(Overlay({"get_events": answer}, client))
            options = verbs.Options(Path(folder), function="1", out=Path(folder, "out.txt"))
            text = captured(lambda: verb(session, options))
            return session, text, options.out.read_text()

    def test_handlers_and_trace_of_a_recording_match_the_machine(self) -> None:
        vm = self.builds[0]
        with tempfile.TemporaryDirectory() as folder:
            listed = self.tool("handlers", "--permission", "full", "--out", f"{folder}/h")
            self.assertEqual(listed.returncode, 0, listed.stdout + listed.stderr)
            written = Path(folder, "h").read_text()
            ordered = self.tool("trace", "--out", f"{folder}/t")
            self.assertEqual(ordered.returncode, 0, ordered.stdout + ordered.stderr)
            steps = [line.split("\t") for line in Path(folder, "t").read_text().splitlines() if line[0] != "#"]
        idle = owned_vm.never_run()
        self.assertIn(f"{len(vm.handlers)} handler functions, {len(vm.handlers) - len(idle)} chosen, "
                      f"{len(idle)} never chosen", listed.stdout)
        for name, index in vm.handlers.items():
            self.assertRegex(written, rf"slot {vm.opcodes[name]} \| f{index}( op_\w+)? \| "
                                      + ("never chosen" if name in idle else r"\d+x"))
            self.assertIn(f"== f{index}, slot {vm.opcodes[name]} ==", written)
        self.assertEqual(len(steps), self.facts["dispatches"])
        self.assertEqual(steps[0], [str(vm.opcodes["push_const"]), f"f{vm.handlers['push_const']}"])
        self.assertIn("the whole recorded order", ordered.stdout)

    def test_a_long_table_is_read_in_pages_and_an_empty_slot_has_no_function(self) -> None:
        answer = records("11", 0, [(0, 4, 3), (1, 2999, 4), (2, 4, 3)])
        session, text, written = self.on_samples(answer, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn("3 handler functions, 2 chosen, 1 never chosen, 2 slots without a function", text)
        self.assertGreater(len([1 for tool, _ in session.client.calls if tool == "inspect_wasm"]), 1)
        self.assertRegex(written, r"slot 1/4/7/[0-9/]+/2998 \| f3 \| 2x \(slot 4: 2\)\n")
        self.assertRegex(written, r"/2999 \| f4 \| 1x")
        self.assertIn("slot 3000/3001 | no function\n", written)
        self.assertEqual(written.count("\n== f"), 3)
        session, _, written = self.on_samples(answer, verbs.handlers, "--permission", "read-only")
        self.assertNotIn("== f", written)
        self.assertEqual(session.missing, ["the code of the handlers: this permission level omits captured content"])

    def test_a_lost_refused_or_gapped_order_is_never_called_whole(self) -> None:
        session, text, written = self.on_samples(records("11", 0, [(0, 0, 2), (1, 1, 3)]), verbs.trace)
        self.assertIn("the whole order: no sample was lost", text)
        self.assertEqual((session.missing, written.splitlines()[2:]), ([], ["0\tf2", "1\tf3"]))
        for chosen, said, line in (
                ([(0, 0, 2), (3, 1, 3)], "2 samples lost", "# GAP: 2 samples lost"),
                ([(0, 0, 2), "gap", (1, 1, 3)], "gap native_wasm_indirect_budget_incomplete x1",
                 "# GAP: native_wasm_indirect_budget_incomplete"),
                ([(0, 0, 2), ("omitted", 1, 9), (1, 1, 3)], "9 executions refused", "# GAP: 9 executions refused in one window")):
            session, text, written = self.on_samples(records("11", 0, chosen), verbs.trace)
            self.assertIn("NOT the whole order: " + said, text)
            self.assertEqual(written.splitlines()[2:], ["0\tf2", line, "1\tf3"])
            self.assertIn(said, session.missing[-1])
            _, text, written = self.on_samples(records("11", 0, chosen), verbs.handlers)
            self.assertIn("1 not sampled", text)
            self.assertNotIn("never chosen", text + written)

    def test_a_repeated_count_of_one_window_is_not_added_up(self) -> None:
        """A window's count can be written more than once, and only the largest is its count."""
        chosen = [(0, 0, 2), ("omitted", 5, 40), ("omitted", 5, 100), ("omitted", 5, 3), (1, 1, 3), ("omitted", 9, 7)]
        _, text, written = self.on_samples(records("11", 0, chosen), verbs.trace)
        self.assertIn("NOT the whole order: 107 executions refused", text)
        self.assertEqual(written.splitlines()[2:], ["0\tf2", "# GAP: 100 executions refused in one window", "1\tf3",
                                                    "# GAP: 7 executions refused in one window"])

    def test_a_restarted_numbering_and_mixed_threads_are_said(self) -> None:
        _, text, _ = self.on_samples(records("11", 0, [(0, 0, 2), (0, 1, 3)]), verbs.trace)
        self.assertIn("NOT the whole order: the sampler started its numbering again", text)
        answer = records("11", 0, [(0, 0, 2), (1, 1, 3)])

        def threaded(**arguments):
            page = answer(**arguments)
            return page | {"events": [row | {"thread_id": at} for at, row in enumerate(page["events"])]}
        written = self.on_samples(threaded, verbs.trace)[2]
        self.assertEqual(written.splitlines()[2:], ["# 2 threads are mixed here; the last column says which",
                                                    "0\tf2\tthread 0", "1\tf3\tthread 1"])

    def test_each_br_table_arm_has_its_code_and_the_helpers_it_calls(self) -> None:
        answer = records("12", self.arm_site, [(0, 0, None), (1, 1, None), (2, 2, None), (3, 9, None)], indirect=False)
        session, text, written = self.on_samples(answer, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn("4 arms, 4 chosen, 0 never chosen\n  the br_table is given `l0`\n", text)
        self.assertRegex(written, r"slot 0 \| code at \d+ to \d+, calls f2 \| 1x\n")
        self.assertRegex(written, r"slot 1 \| code at \d+ to \d+, calls f3, f4 \| 1x\n")
        self.assertRegex(written, r"slot any other \| code at \d+ to \d+ \| 1x\n")
        self.assertIn("== f4 ==\ncalled by slot 1\n", written)
        order = [line.split("\t")[0] for line in self.on_samples(answer, verbs.trace)[2].splitlines()[2:]]
        self.assertEqual(order, ["0", "1", "2", "9"])
        session, _, written = self.on_samples(answer, verbs.handlers, "--permission", "read-only")
        self.assertIn("slot 1 | its code was not read | 1x\n", written)
        self.assertEqual(session.missing, ["readable code of function 1: this permission level omits captured content"])

    def test_arms_that_share_code_are_told_apart_by_their_slots(self) -> None:
        answer = records("13", self.shared_site, [(0, 0, None), (1, 2, None), (2, 1, None)], indirect=False)
        session, text, written = self.on_samples(answer, verbs.handlers)
        self.assertEqual(session.missing, [])
        self.assertIn("3 arms, 2 chosen, 1 never chosen", text)
        self.assertRegex(written, r"slot 0, 2 \| code at \d+ to \d+, calls f2 \| 2x \(slot 0: 1, slot 2: 1\)\n")
        self.assertRegex(written, r"slot 1, 3 \| code at \d+ to \d+, calls f3 \| 1x")
        self.assertRegex(written, r"slot any other \| .*never chosen\n")

    def rerun(self, words: list[int], confirm: bool = True, level: str = "full", samples: list | None = None) -> tuple[Session, str]:
        """`rerun` on the machine that decrypts its program, with the page's script from a stand-in, and the recording too or
        these samples in its place."""
        script = f"const words = {words};".encode()
        artifact = {"artifact_id": "90", "kind": "javascript", "byte_size": len(script), "sha256": "5" * 64, "url": "http://127.0.0.1/a.js"}
        function = {"kind": "wasm", "function": 1, "id": 1, "module_sha256": hashlib.sha256(self.sealed).hexdigest()}
        steps = [f"wasm:1:{one}" for one in self.sealed_order]

        def artifacts(kind=None, **rest):
            return client.call("get_artifacts", kind=kind, **rest) if kind != "javascript" else {
                "artifacts": [artifact], "query": {"limited": False, "budget_exhausted": False}}

        def text(artifact_id, **rest):
            return {"text": script.decode(), "next_offset": None} if artifact_id == "90" else \
                client.call("get_artifact_text", artifact_id=artifact_id, **rest)

        def dispatchers(id=None, **_):
            if id is None:
                return {"complete": True, "index": {"error": None, "complete": True}, "dispatchers": [{
                    "function": function, "offset": self.sealed_site, "executions": len(steps), "handler_count": 3, "form": "call",
                    "handlers": [{"handler": one, "count": steps.count(one)} for one in set(steps)], "handlers_truncated": False}]}
            return {"sequence": {"choices": [{"handler": one, "depth": 1, "step": at} for at, one in enumerate(steps)], "exhausted": True, "index_complete": True}}
        with tempfile.TemporaryDirectory() as folder, self.backend.client("--permission", level) as client:
            session = Session(Overlay({
                **({"list_recording_streams": lambda **_: WHOLE, "get_recording_dispatchers": dispatchers} if samples is None else
                   {"list_recording_streams": lambda **_: {"recorded": False, "streams": []},
                    "get_events": records("14", self.sealed_site, samples)}),
                "get_artifacts": artifacts, "get_artifact_text": text}, client))
            said = captured(lambda: verbs.rerun(session, verbs.Options(
                Path(folder), out=Path(folder, "out.txt"), confirm_offline_execution=confirm, inputs=Inputs(words=["64=90"]))))
            return session, said

    def test_a_program_decrypted_as_it_runs_is_read_from_one_more_run(self) -> None:
        session, said = self.rerun(self.sealed_words)
        self.assertEqual(session.missing, [])
        self.assertIn("it chose what the recording says at all 5 steps, so these inputs are the page's", said)
        self.assertIn("the counter stands at [16]; f2 puts each word at [24], from the words at 64", said)
        self.assertRegex(said, r"\n +0 +slot +1  f4  5  x1\n +2 +slot +2  f5  x1\n +3 +slot +1  f4  7  x1\n +5 +slot +2  f5  x1\n"
                               r" +6 +slot +0  f3  x1\n")
        self.assertIn("never read, so still encrypted here: 7-8", said)

    def test_a_run_with_other_inputs_is_not_called_the_pages(self) -> None:
        session, said = self.rerun([self.sealed_words[0], *self.sealed_words[1:2], self.sealed_words[2] ^ 2, *self.sealed_words[3:]])
        self.assertIn("it leaves the recorded order at step 2 of 5", said)
        self.assertTrue(any(line.startswith("the run that the page made") for line in session.missing), session.missing)

    def test_a_run_is_compared_with_samples_that_are_all_there(self) -> None:
        slots = [{4: 1, 5: 2, 3: 0}[function] for function in self.sealed_order]
        chosen = [(at, slot, function) for at, (slot, function) in enumerate(zip(slots, self.sealed_order))]
        session, said = self.rerun(self.sealed_words, samples=chosen)
        self.assertEqual(session.missing, [])
        self.assertIn("it chose what the samples say at all 5 steps, so these inputs are the page's", said)
        session, said = self.rerun(self.sealed_words, samples=[*chosen[:3], (3, 0, 3)])
        self.assertIn("it leaves the sampled order at step 4 of 4: another input than the page's", said)
        self.assertEqual([line.partition(":")[0] for line in session.missing], ["the run that the page made"])
        for some in ([*chosen[:2], *chosen[3:]], [*chosen[:2], "gap", *chosen[2:4]]):
            session, said = self.rerun(self.sealed_words, samples=some)
            self.assertIn("there is no whole order of the page to compare with", said)
            self.assertEqual([line.partition(":")[0] for line in session.missing], ["whether the page made this run"])

    def test_which_order_a_run_is_compared_with(self) -> None:
        """Threads that are mixed are told apart, and a run may be one that the samples show in two parts."""
        steps = [rerun.Ran(slot) for slot in (3, 1, 4)]

        def compared(*runs: list, stream: dict | None = None, holes: str | None = None) -> bool | None:
            handlers = [Handler(f"f{slot}", "", "", [slot]) for slot in (1, 3, 4)]
            return rerun.compared(Machine(SimpleNamespace(stream=stream), handlers, [Run("", steps) for steps in runs], holes=holes), steps)[0]
        whole = [Step("f3", 0, 3, 1), Step("f1", 0, 1, 1), Step("f4", 0, 4, 1)]
        other = [Step("f4", 0, 4, 2), Step("f3", 0, 3, 2)]
        self.assertTrue(compared(whole))
        self.assertTrue(compared(["2 threads are mixed here", whole[0], other[0], whole[1], other[1], whole[2]]))
        self.assertTrue(compared(other, whole))
        self.assertTrue(compared([*whole, *other]))
        self.assertTrue(compared(whole[:1], whole[1:]))
        self.assertIs(compared(whole[:1], whole[1:], stream={"stream": 1}), False)
        self.assertIs(compared(other), False)
        self.assertIs(compared([*whole[:2], Step("f4", 0, 9, 1)]), False)
        self.assertTrue(compared([Step("f3"), Step("f1"), Step("f4")], stream={"stream": 1}))
        self.assertIsNone(compared())
        self.assertIsNone(compared(whole[:2], holes="1 samples lost"))
        self.assertTrue(compared(whole, holes="1 samples lost"))

    def test_captured_code_runs_only_when_that_was_confirmed(self) -> None:
        with self.assertRaisesRegex(verbs.Failed, "--confirm-offline-execution"):
            self.rerun(self.sealed_words, confirm=False)
        with self.assertRaisesRegex(verbs.Failed, "--permission full"):
            self.rerun(self.sealed_words, level="read-only")

    def test_no_program_bytes_says_where_to_look(self) -> None:
        with self.backend.client("--permission", "full") as client:
            session = Session(Overlay({"get_artifacts": lambda kind=None, **_: {
                "artifacts": [], "query": {"limited": False, "budget_exhausted": False}}}, client))
            text = captured(lambda: verbs.program(session, verbs.Options(Path("unused"))))
        self.assertIn("no program bytes saved", text)
        self.assertIn("encrypted with run-time state", text)
        self.assertIn(f"{self.facts['dispatches']} steps in 1 runs, from recording, all of them", text)
        self.assertIn("the code of the handlers: the module was not stored", session.missing)

    def test_samples_with_a_gap_are_not_the_whole_program(self) -> None:
        def summary(**_):
            return {"events": {"named_gaps": [{"reason": "native_wasm_dispatch_queue_full"}]}}
        with self.backend.client("--permission", "full") as client:
            for answers, whole in (({}, True), ({"get_session_summary": summary}, False)):
                session = Session(Overlay({"get_events": self.samples, **answers}, client))
                site = next(site for site in machine.sites(session) if site.source == "samples")
                built = report.build(session, site, [site], 20_000)
                self.assertEqual((site.whole, built.holes is None), (whole, whole))
                self.assertEqual(bool(session.missing), not whole)


if __name__ == "__main__":
    if not (TARGET / "reb-api").is_file():
        sys.exit(f"no reb-api in {TARGET}; run make origin-trace-backend")
    unittest.main()
