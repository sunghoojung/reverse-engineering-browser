#!/usr/bin/env python3
"""Checks of tools/vmre.py on owned modules: every verb, two permission levels, and what it refuses.

A private backend serves a session of the owned machine in agent_swarm/owned_vm.py.
Dispatch samples and the page's Console come from stand-ins here, because only a
browser writes them. No browser runs.
"""

from __future__ import annotations

import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from agent_swarm import owned_vm
from agent_swarm.backend import Backend
from vmre_kit import bytecode, machine, verbs
from vmre_kit.mcp import TARGET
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
    """A connection whose named tools are answered here. Everything else goes to `under`, if there is one."""

    def __init__(self, answers: dict, under=None):
        self.answers, self.under, self.calls = answers, under, []
        self.tools = set(answers) | (under.tools if under else set())

    def call(self, tool: str, /, **arguments) -> dict:
        self.calls.append((tool, arguments))
        if tool in self.answers:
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
            verbs.run(session, "scan", verbs.Options(Path("unused")), set())
        self.assertEqual([tool for tool, _ in session.client.calls], ["get_requests"])
        session.check_scope({"owned.example"})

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
        session = Session(Overlay({"get_native_console": listing, "native_console_action": act}))
        with self.assertRaisesRegex(verbs.Failed, "--confirm-page-code"):
            verbs.inputs(session, options)
        self.assertEqual(session.client.calls, [])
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
                                      rf"{self.facts['dispatches']} steps, 38 handlers, from recording\n")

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
