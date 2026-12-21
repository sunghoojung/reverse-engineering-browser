#!/usr/bin/env python3
"""A short, fixed amount of the agent swarm: load, invariants and the playbook, on owned modules.

The long load is `make agent-swarm-stress`. Each check of the harness is also
shown a broken state here, because a check that cannot fail proves nothing.
"""

from __future__ import annotations

import contextlib
import fcntl
from pathlib import Path
import socket
import sys
import tempfile
import threading
import unittest

from agent_swarm import owned_vm, playbook, stress
from agent_swarm.backend import Backend
from agent_swarm.reading import State, Undefined, predict
from vmre_kit.mcp import TARGET, Client


class CountingProxy:
    """Passes bytes to the backend and counts the connections it took."""

    def __init__(self, port: int):
        self.port, self.accepted = port, 0
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.url = f"http://127.0.0.1:{self.listener.getsockname()[1]}"
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self) -> None:
        while True:
            try:
                near, _ = self.listener.accept()
            except OSError:
                return
            self.accepted += 1
            far = socket.create_connection(("127.0.0.1", self.port))
            for source, sink in ((near, far), (far, near)):
                threading.Thread(target=self._copy, args=(source, sink), daemon=True).start()

    def _copy(self, source: socket.socket, sink: socket.socket) -> None:
        """The backend answers only to its own address, so the Host line gets it back."""
        try:
            while data := source.recv(65536):
                sink.sendall(data.replace(self.url[7:].encode(), f"127.0.0.1:{self.port}".encode()))
        except OSError:
            pass
        with contextlib.suppress(OSError):
            sink.shutdown(socket.SHUT_WR)


class Words(unittest.TestCase):
    def test_a_claim_is_evaluated_as_the_machine_would(self) -> None:
        before = State(100, [7, 3], {72: 5})
        for does, pc, stack in (("pop 2; push (s2 - s1)", 100, [4]), ("words 1; pop 1; push (s1 - k)", 104, [7, 0xFFFFFFFB]),
                                ("words 1; push mem[k + 64]", 104, [7, 3, 5]), ("jump k", 8, [7, 3]),
                                ("pop 1; if (s1 == 0) jump k else next", 104, [7]), ("nothing", 100, [7, 3])):
            after = predict(does, before, 8)
            self.assertEqual((after.pc, after.stack), (pc, stack), does)
        self.assertEqual(before, State(100, [7, 3], {72: 5}))
        self.assertEqual(predict("words 1; pop 1; mem[k + 64] = s1", before, 8).memory, {72: 3})
        with self.assertRaises(Undefined):
            predict("pop 2; push (s2 / s1)", State(0, [1, 0]), 0)
        for text in ("adds them", "push __import__('os')", "push s9", "pop 5", "push (s1", "push s1.real"):
            with self.assertRaises(ValueError, msg=text):
                predict(text, before, 8)

    def test_a_walk_stops_at_the_first_step_the_notes_cannot_explain(self) -> None:
        words, order = [5, 40, 6, 9], [1, 2, 3]
        right = {1: "words 1; push k", 2: "pop 1", 3: "stop"}
        self.assertEqual(playbook.follow(words, order, right, 400), (3, None))
        self.assertEqual(playbook.follow(words, order, {**right, 1: "jump k"}, 400),
                         (1, "the program left the captured bytes"))
        self.assertEqual(playbook.follow(words, order, {1: right[1], 2: right[2]}, 400), (2, "f3 has no accepted note"))
        self.assertIn("chose f1 before and f2", playbook.follow([5, 5], [1, 2], {1: "nothing"}, 0)[1])


class OnABackend(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory(prefix="agent-swarm-test-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        # Few other functions: a debug backend decodes the module again for every offline run.
        self.builds = [owned_vm.build(changed, filler=20) for changed in (False, True)]
        self.facts = owned_vm.write_session(self.root, self.builds)
        self.backend = Backend(self.root)
        self.addCleanup(self.backend.close)

    def test_clients_that_read_write_and_die_leave_nothing_wrong(self) -> None:
        report = stress.run(self.backend, self.builds[0], 4, turns=16, deaths=5)
        self.assertEqual((report["broken"], report["errors"]), ([], {}))
        self.assertEqual(report["clients_killed_mid_call"], 5)
        self.assertGreaterEqual(report["refused_as_expected"]["pasted value"], 4)
        self.assertGreater(report["contested_steps"], 0)
        self.assertEqual({tool for tool, row in report["latency_ms"].items() if row["calls"]},
                         {"get_wasm_annotations", "get_wasm_functions", "get_wasm_value_flow", "inspect_wasm",
                          "get_recording_dispatchers", "get_recording_steps", "search_wasm_inspection",
                          "get_wasm_module_diff", "get_wasm_identification", "wasm_annotation_action"}
                         | ({"get_wasm_pseudocode", "get_wasm_function_graph"} & set(report["latency_ms"])))

    def test_the_end_check_sees_a_lost_write_a_torn_one_and_a_held_lock(self) -> None:
        name = "w0_g1_f9"
        with self.backend.client(*stress.WORKER) as client:
            client.call("wasm_annotation_action", body={
                "action": "set_wasm_annotations", "sha256": self.builds[0].sha256,
                "entries": [{"function": 9, "name": name, "comment": "half"}, {"function": 10, "name": "stranger"}]})
        ledger = stress.Ledger(acknowledged={9: name, 11: "w0_g2_f11"}, written={name})
        ledger.increments[1] = 2
        lock = next(self.root.rglob("*.reb-workspace-lock-v1"))
        with lock.open("rb") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            stress.check_end(self.backend, self.builds[0], ledger)
        found = "\n".join(ledger.broken)
        for text in ("'w0_g2_f11' was acknowledged and None is stored", "function 9 is stored torn", "'stranger', which nobody",
                     "counted 0 steps and 2 were acknowledged", "held lock"):
            self.assertIn(text, found)

    def test_one_client_uses_one_connection(self) -> None:
        proxy = CountingProxy(int(self.backend.url.rsplit(":", 1)[1]))
        self.addCleanup(proxy.listener.close)
        with Client(self.backend.reb_api, ["--base-url", proxy.url], ["--permission", "read-only"]) as client:
            for _ in range(20):
                client.call("get_wasm_annotations", artifact_id=owned_vm.MODULE_A)
        self.assertLessEqual(proxy.accepted, 2)

    def test_the_playbook_names_every_handler_and_the_review_finds_every_fault(self) -> None:
        report = playbook.run(self.backend, self.builds, 3)
        self.assertTrue(playbook.holds(report), report)
        self.assertEqual(sorted(report["faults_made"]), sorted(playbook.FAULTS))
        self.assertEqual(report["rejected"], {"run": 2, "citation": 1, "observation": 1, "format": 1})
        never = len(owned_vm.never_run())
        self.assertEqual(report["build_a"]["status"], {"accepted": 42 - never, "offline": never})
        self.assertEqual(report["build_b"]["status"], {"offline": 42})
        self.assertEqual(report["walk"]["agree"], self.facts["dispatches"])
        self.assertEqual(report["events"]["claims taken back"], 1)
        self.assertEqual(report["events"]["pasted credential refused by the store"], 1)
        self._a_wrong_effect_is_rejected()

    def _a_wrong_effect_is_rejected(self) -> None:
        """Every third handler's note with another handler's effect, on the session the playbook left."""
        board = playbook.Board([])
        with playbook.Lead(self.backend, board, "lead", playbook.LEAD) as lead, \
                playbook.Reviewer(self.backend, board, 5) as reviewer:
            module = next(module for module in lead.survey() if module.site)
            rows = lead.notes(module, "commented")
            notes = {function: playbook.parse(rows[function]["analyst_comment"]) for function in self.builds[0].truth}
            reviewer.machine = {"pc": owned_vm.PC, "sp": owned_vm.SP, "stop": owned_vm.HALTED}
            order = sorted(notes)
            for place in range(0, len(order), 3):
                function = order[place]
                note = notes[function]
                reviewer.check(module, function, note)
                with self.assertRaises(playbook.Rejected, msg=note["does"]) as caught:
                    reviewer.check(module, function, {**note, "does": notes[order[place - 1]]["does"]})
                self.assertEqual(caught.exception.check, "run")


if __name__ == "__main__":
    if not (TARGET / "reb-api").is_file():
        sys.exit(f"no reb-api in {TARGET}; run make origin-trace-backend")
    unittest.main()
