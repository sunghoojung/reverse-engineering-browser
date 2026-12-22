#!/usr/bin/env python3
"""Checks of tools/vmre.py on owned modules: every verb, two permission levels, and what it refuses.

A private backend serves a session of the owned machine in agent_swarm/owned_vm.py.
Dispatch samples and the page's Console come from stand-ins here, because only a
browser writes them. No browser runs.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from agent_swarm import owned_vm
from agent_swarm.backend import Backend
from vmre_kit import bytecode, machine, verbs
from vmre_kit.mcp import TARGET, Refused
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


def captured(act) -> str:
    text = io.StringIO()
    with contextlib.redirect_stdout(text):
        act()
    return text.getvalue()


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
                {"id": f"R{row}", "method": "POST", "path": f"/{row % 20}"}
                for row in range(offset, min(total, offset + limit))]}
        session = Session(Overlay({
            "get_requests": requests, "get_request_stack": lambda **_: {"frames": []},
            "get_artifacts": lambda **_: {"artifacts": [], "query": {"limited": False, "budget_exhausted": False}},
            "get_events": lambda **_: {"events": [], "query": {"limited": False, "budget_exhausted": False}},
            "list_recording_streams": lambda **_: {"recorded": True, "streams": [{"stream": 1}]},
            "get_recording_dispatchers": lambda **_: {"complete": False, "index": {"error": None}, "dispatchers": []}}))
        text = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"), requests=300)))
        self.assertIn("5000 requests that send data; the first 300 are grouped here", text)
        self.assertIn("paths: 8 of 20 shown", text)
        self.assertIn("no interpreter: the recording shows no interpreter so far", text)
        self.assertIn("4700 of 5000 requests of method:POST: raise --requests", session.missing)
        self.assertIn("part of stream 1: the index is still being built", session.missing)
        whole = Session(session.client)
        text = captured(lambda: verbs.scan(whole, verbs.Options(Path("unused"), requests=9000, rows=99)))
        self.assertIn("5000 requests that send data\n", text)
        self.assertNotIn("shown", text)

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
        self.assertIn("JavaScript: not observed", text)

    def test_the_selector_is_shifted_only_as_the_code_says(self) -> None:
        def note(switch: str) -> str:
            session = mock.Mock()
            session.readable.return_value = [((90, 120), switch)]
            return machine.selector_note(session, machine.Site("s", "1", 0, 100, 1, 1, "samples", True))
        self.assertIn("`l2` = selector + 4 (mod 2^32)", note("switch (l2 - 4) {"))
        self.assertIn("`l7 = i32.load(p0)` = selector - 1", note("switch ((l7 = i32.load(p0)) + 1) {"))
        self.assertIn("the selector is `i32.load8_u(l1, offset 77)` itself", note("switch (i32.load8_u(l1, offset 77)) {"))
        self.assertIn("no fixed offset", note("switch (i32.load((i32.load(p1) & 127) << 2) - 2) {"))
        self.assertNotIn("= selector", note("switch ((l2 - 4) & (l3 + 1)) {"))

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

    def test_inputs_never_acts_in_a_page_nobody_named(self) -> None:
        for before, after, named, sources in (
                ("https://not-named.example", None, set(), 0), ("null", None, {"null"}, 0),
                ("https://127.0.0.1@not-named.example", None, {"127.0.0.1"}, 0),
                ("https://named.example:8443", "https://not-named.example", {"named.example"}, 1)):
            session = self.console(before, after or before, named)
            options = verbs.Options(Path("unused"), seconds=0, confirm_page_code=True)
            with self.assertRaisesRegex(NotAuthorized, "--authorized"):
                verbs.inputs(session, options)
            ran = [body["body"]["source"] for tool, body in session.client.calls
                   if body.get("body", {}).get("action") == "evaluate"]
            self.assertEqual(len(ran), sources, before)

    def console(self, before: str, after: str, named: set, content: bool = True) -> Session:
        reloaded = []

        def act(body):
            reloaded.extend([1] if "reload" in body.get("source", "") else [])
            return {"session_id": "s"}
        return Session(Overlay({
            "get_session_context": lambda **_: {"mcp_admission": {"content_reads": content}},
            "get_native_console": lambda **_: {"binding_id": "b", "targets": [
                {"id": "new" if reloaded else "old", "frame": "top", "origin": after if reloaded else before}]},
            "native_console_action": act}), named)

    def test_inputs_wants_a_level_that_shows_the_result(self) -> None:
        session = self.console("http://127.0.0.1:1", "http://127.0.0.1:1", set(), content=False)
        with self.assertRaisesRegex(verbs.Failed, "--permission full"):
            verbs.inputs(session, verbs.Options(Path("unused"), confirm_page_code=True))
        self.assertEqual([tool for tool, _ in session.client.calls], ["get_session_context"])

    def test_inputs_asks_first_and_reads_the_new_document(self) -> None:
        reloaded = []

        def listing(**_):
            return {"binding_id": "b", "targets": [
                {"id": "new" if reloaded else "old", "frame": "top", "origin": "http://127.0.0.1:1"},
                {"id": "ad", "frame": "child", "origin": "http://127.0.0.1:2"}]}

        def act(body):
            if body["action"] == "connect_live":
                return {"session_id": "s-" + body["target_id"]}
            if body["action"] == "evaluate" and "reload" in body["source"]:
                reloaded.append(body["target_id"])
            if "JSON.stringify(seen)" in body.get("source", ""):
                return {"text": json.dumps({'["navigator","language","en"]': 3}), "truncated": False}
            return {}
        options = verbs.Options(Path("unused"), seconds=0)
        blind = Session(Overlay({}))
        with self.assertRaisesRegex(verbs.Failed, "permission"):
            verbs.inputs(blind, options)
        session = Session(Overlay({"get_native_console": listing, "native_console_action": act, "get_session_context":
                                   lambda **_: {"mcp_admission": {"content_reads": True}}}))
        with self.assertRaisesRegex(verbs.Failed, "--confirm-page-code"):
            verbs.inputs(session, options)
        self.assertEqual([tool for tool, _ in session.client.calls], ["get_session_context"])
        options.confirm_page_code = True
        text = captured(lambda: verbs.inputs(session, options))
        self.assertEqual(reloaded, ["old"])
        self.assertIn('x3 ["navigator","language","en"]', text)
        opened = [body["body"]["target_id"] for tool, body in session.client.calls
                  if body.get("body", {}).get("action") == "connect_live"]
        closed = [body["body"]["session_id"] for tool, body in session.client.calls
                  if body.get("body", {}).get("action") == "stop"]
        self.assertEqual((opened, closed), (["old", "new"], ["s-old", "s-new"]))


class OnASession(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.folder = tempfile.TemporaryDirectory(prefix="vmre-test-")
        cls.addClassCleanup(cls.folder.cleanup)
        root = Path(cls.folder.name)
        cls.builds = [owned_vm.build(), owned_vm.build(True)]
        module, cls.site = byte_machine()
        cls.facts = owned_vm.write_session(root, cls.builds, [module])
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
        self.assertRegex(done.stdout, rf"function {self.builds[0].run} at byte \d+ of artifact 1: "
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
        rows = [{"artifact_id": BYTE_MACHINE, "monotonic_time_ns": str(1000 * index), "wasm_observation": {
            "status": "decoded", "function_index": 1, "module_byte_offset": self.site, "selector": index % 2,
            "table_count": 200}} for index in range(9000)]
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
            session = Session(client)
            text, _ = verbs._stack(session, {"id": "4242:R65154:795657"})
        self.assertEqual((text, session.missing), ("not recorded", []))

    def test_call_indirect_samples_are_an_interpreter(self) -> None:
        def indirect(type="", **_):
            rows = [{"artifact_id": BYTE_MACHINE, "monotonic_time_ns": str(1000 * index), "wasm_observation": {
                "status": "decoded", "function_index": 1, "module_byte_offset": self.site, "slot": 5 + index % 3,
                "resolution": "resolved", "callee_function_index": index % 3}} for index in range(30)]
            rows = rows if "wasm_indirect_observation" in type.split(",") else []
            return {"events": rows, "query": {"limited": False, "budget_exhausted": False, "next_after": None}}
        with self.backend.client("--permission", "full") as client:
            session = Session(Overlay({"get_events": indirect}, client))
            options = verbs.Options(Path("unused"), function=1)
            scanned = captured(lambda: verbs.scan(session, verbs.Options(Path("unused"), rows=99)))
            listed = captured(lambda: verbs.program(session, options))
            with self.assertRaisesRegex(verbs.Failed, "function 999"):
                verbs.program(session, verbs.Options(Path("unused"), function=999))
        self.assertIn(f"function 1 at byte {self.site} of artifact {BYTE_MACHINE}: 30 steps, 3 handlers, from samples, "
                      "by call_indirect\n", scanned)
        self.assertIn("table slots: f0=5, f1=6, f2=7", listed)
        self.assertIn("[x5: f0 f1 f2 f0 f1 f2]", listed)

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

    def test_samples_with_a_gap_are_not_the_whole_program(self) -> None:
        def summary(**_):
            return {"events": {"named_gaps": [{"reason": "native_wasm_dispatch_queue_full"}]}}
        with self.backend.client("--permission", "full") as client:
            for answers, whole in (({}, True), ({"get_session_summary": summary}, False)):
                session = Session(Overlay({"get_events": self.samples, **answers}, client))
                site = next(site for site in machine.sites(session) if site.source == "samples")
                self.assertEqual((site.whole, machine.steps(session, site, 20_000)[1]), (whole, whole))
                self.assertEqual(bool(session.missing), not whole)


if __name__ == "__main__":
    if not (TARGET / "reb-api").is_file():
        sys.exit(f"no reb-api in {TARGET}; run make origin-trace-backend")
    unittest.main()
