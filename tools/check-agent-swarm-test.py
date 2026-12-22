#!/usr/bin/env python3
"""A short, fixed amount of the agent swarm: load, invariants and the playbook, on owned modules.

The long load is `make agent-swarm-stress`. Each check of the harness is also
shown a broken state here, because a check that cannot fail proves nothing.
"""

from __future__ import annotations

from collections import Counter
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
from agent_swarm.reading import WORD, State, Undefined, name_for, predict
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
        self.assertEqual((before.pc, before.stack, before.memory), (100, [7, 3], {72: 5}))
        self.assertEqual(predict("words 1; pop 1; mem[k + 64] = s1", before, 8).memory, {72: 3})
        for does in ("pop 2; push (s2 /u s1)", "pop 2; push (s2 / s1)", "pop 2; push (s2 % s1)"):
            with self.assertRaises(Undefined):
                predict(does, State(0, [1, 0]), 0)
        for text in ("adds them", "push __import__('os')", "push s9", "pop 5", "push (s1", "push s1.real", "push s1 + s2",
                     "words 1; ", "push 99999999999", "call a.b(c)", "push " + "(" * 5000):
            with self.assertRaises(ValueError, msg=text[:40]) as caught:
                predict(text, before, 8)
            self.assertNotIn(text, str(caught.exception))

    def test_signed_and_unsigned_are_different_words(self) -> None:
        minus, least = 0xFFFFFFFB, 1 << 31
        for expression, value in (("(s2 < s1)", 1), ("(s2 <u s1)", 0), ("(s2 > s1)", 0), ("(s2 >u s1)", 1), ("(s2 / s1)", 0xFFFFFFFE),
                                  ("(s2 /u s1)", minus // 2), ("(s2 % s1)", WORD), ("(s2 %u s1)", 1), ("(s2 >> s1)", 0xFFFFFFFE),
                                  ("(s2 >>> s1)", minus >> 2), ("(s2 <= s1)", 1), ("(s2 >=u s1)", 1)):
            self.assertEqual(predict(f"push {expression}", State(0, [minus, 2]), 0).stack[-1], value, expression)
        with self.assertRaises(Undefined):
            predict("push (s2 / s1)", State(0, [least, WORD]), 0)
        self.assertEqual(predict("push (s2 % s1)", State(0, [least, WORD]), 0).stack[-1], 0)

    def test_the_order_check_says_nothing_about_values(self) -> None:
        """Its limit, kept here so nobody calls it a check of the effects again."""
        words, order = [5, 40, 5, 41, 6, 9], [1, 1, 2, 3]
        notes = {1: "words 1; push k", 2: "pop 2; push (s2 + s1)", 3: "stop"}
        for effect in ("pop 2; push (s2 + s1)", "pop 2; push (s2 * s1)", "nothing"):
            self.assertEqual(playbook.follow(words, order, {**notes, 2: effect}, 400), (4, None))

    def test_a_lost_claim_does_not_use_up_the_only_function_a_fault_fits(self) -> None:
        board = playbook.Board(["worker dies with a claim", "swapped operands", "wrong byte range"])
        self.assertTrue(board.take("worker dies with a claim", 7))
        self.assertEqual(board.plant("words 1; pop 2; push (s2 - s1)", True, 7), "swapped operands")
        self.assertIsNone(board.plant("words 1; pop 2; push (s2 - s1)", True, 7))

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
        self.assertEqual({kind: row["planted"] for kind, row in report["faults"].items()},
                         dict(Counter(fault.kind for fault in playbook.FAULTS.values())))
        never = len(owned_vm.never_run())
        count = len(self.builds[0].handlers)
        self.assertEqual(report["build_a"]["status"], {"accepted": count - never, "offline": never})
        self.assertEqual(report["build_b"]["status"], {"offline": count})
        self.assertEqual(report["walk"]["in_order"], self.facts["dispatches"])

    def modules(self) -> tuple[playbook.Lead, playbook.Reviewer, playbook.Module, playbook.Module]:
        """A lead and a reviewer at work, with the machine already described."""
        board = playbook.Board([])
        lead, reviewer = playbook.Lead(self.backend, board, "lead", playbook.LEAD), playbook.Reviewer(self.backend, board, 5)
        self.addCleanup(lead.client.close)
        self.addCleanup(reviewer.client.close)
        self.backend.wait_for_index(lead.client)
        found = lead.survey()
        reviewer.machine = {"pc": owned_vm.PC, "sp": owned_vm.SP, "stop": owned_vm.HALTED,
                            "scratch": [owned_vm.RIGHT, owned_vm.LEFT, owned_vm.RESULT]}
        old = next(module for module in found if module.site)
        return lead, reviewer, old, next(module for module in found if module is not old)

    def function(self, name: str, new: bool = False) -> int:
        vm = self.builds[new]
        return {**vm.handlers, **vm.helpers}[name]

    def note(self, module: playbook.Module, handler: str, does: str, **changes) -> dict:
        function = self.function(handler, module.site is None)
        return {"status": "proposed", "name": name_for(does, function), "does": does,
                "evidence": playbook.cite(module, function), "observed": playbook.observation(module, function),
                "by": "worker-1", **changes}

    def test_a_wrong_note_is_rejected_for_the_right_reason(self) -> None:
        _, reviewer, module, _ = self.modules()
        pop = "pop 2; push (s2 {} s1)".format
        secret = "16 00 00 00 28"
        ran = playbook.observation(module, self.builds[0].handlers["xor"])
        right = [("sub", pop("-")), ("lt_s", pop("<")), ("lt_u", pop("<u")), ("shr_s", pop(">>")), ("div_s", pop("/")),
                 ("gt_u", pop(">u")), ("store_local", "words 1; pop 1; mem[k + 64] = s1"), ("dup", "pop 1; push s1; push s1"),
                 ("lt_s_const", "words 1; pop 1; push (s1 < k)"), ("div_s_const", "words 1; pop 1; push (s1 / k)"),
                 ("pop_left", f"pop 1; mem[{owned_vm.LEFT}] = s1"), ("push", f"push mem[{owned_vm.RESULT}]")]
        wrong = [
            ("run", "sub", pop("+"), {}), ("run", "lt_s", pop("<u"), {}), ("run", "lt_u", pop("<"), {}),
            ("run", "shr_s", pop(">>>"), {}), ("run", "div_s", pop("/u"), {}), ("run", "gt_u", pop(">"), {}),
            ("run", "lt_s_const", "words 1; pop 1; push (s1 <u k)", {}), ("run", "store_local", "words 1; pop 1", {}),
            ("run", "pop_left", "pop 1", {}), ("run", "push", "push mem[20]", {}), ("run", "div_s_const", pop("/"), {}),
            ("run", "host_call", "pop 1", {}), ("run", "drop", "nothing", {}),
            ("name", "xor", pop("^"), {"name": "op_and"}), ("name", "xor", pop("^"), {"name": "op_xor_values"}),
            ("observation", "xor", pop("^"), {"observed": "the recording chose it 999999 times"}),
            ("observation", "xor", pop("^"), {"observed": "never chosen in the recording"}),
            ("observation", "gt_u", pop(">u"), {"observed": ran}),
            ("observation", "xor", pop("^"), {"observed": f"{ran}; program starts {secret}"}),
            ("format", "xor", pop("^"), {"by": f"worker-1, program {secret}"}),
            ("format", "xor", pop("^"), {"carried": secret}), ("format", "xor", pop("^"), {"": secret}),
            ("format", "xor", pop("^"), {"machine": secret}), ("format", "xor", f"{pop('^')}; {secret}", {}),
            ("format", "xor", pop("^"), {"by": f"worker-1\nby: {secret}\nby: worker-1"}),
            ("citation", "xor", pop("^"), {"evidence": "session 7 artifact 1 bytes 1-2"})]
        for handler, does in right:
            reviewer.check(module, self.function(handler), playbook.compose(self.note(module, handler, does)))
        for check, handler, does, changes in wrong:
            text = playbook.compose(self.note(module, handler, does, **changes))
            with self.assertRaises(playbook.Rejected, msg=text) as caught:
                reviewer.check(module, self.function(handler), text)
            self.assertEqual(caught.exception.check, check, text)
            self.assertNotIn(secret, str(caught.exception))

    def test_a_rejection_takes_the_name_away_and_keeps_none_of_the_text(self) -> None:
        lead, reviewer, module, _ = self.modules()
        function = self.builds[0].handlers["mul"]
        note = playbook.compose(self.note(module, "mul", "pop 2; push (s2 * s1)", name="op_add_values"))
        lead.write(module, [playbook.entry(function, None, note, name="op_add_values")])
        rows = lead.notes(module)
        reviewer.judge(module, function, rows[function], rows)
        row = lead.notes(module)[function]
        self.assertIsNone(row.get("analyst_name"))
        self.assertEqual(playbook.parse(row["analyst_comment"]), {
            "status": "rejected", "evidence": playbook.cite(module, function), "review": "name: the tested effect is called op_mul"})

    def test_a_carry_keeps_rejections_and_leaves_live_claims_alone(self) -> None:
        lead, _, old, new = self.modules()
        at, there = self.builds[0].handlers, self.builds[1].handlers
        accepted = playbook.compose(self.note(old, "xor", "pop 2; push (s2 ^ s1)", status="accepted", review="ran as described"))
        rejected = playbook.compose({"status": "rejected", "evidence": playbook.cite(old, at["sub"]), "review": "run: the stack"})
        self.assertEqual(lead.write(old, [playbook.entry(at["xor"], None, accepted, name="op_xor"),
                                          playbook.entry(at["and"], None, accepted, name="op_and"),
                                          playbook.entry(at["sub"], None, rejected)]), set())
        claim = playbook.claim_text("worker-9")
        lead.write(old, [playbook.entry(at["ne"], None, claim)])      # the same words, left over in the old build
        lead.write(new, [playbook.entry(there["and"], None, claim)])
        lead.carry(old, new)
        rows = lead.notes(new)
        moved = playbook.parse(rows[there["xor"]]["analyst_comment"])
        self.assertEqual((moved["status"], moved["name"], moved["carried"], moved["evidence"], "review" in moved),
                         ("proposed", "op_xor", playbook.cite(old, at["xor"]), playbook.cite(new, there["xor"]), False))
        self.assertIsNone(rows[there["xor"]].get("analyst_name"))
        self.assertEqual(rows[there["and"]]["analyst_comment"], claim)
        self.assertIsNone(rows[there["and"]].get("analyst_name"))      # only the name was copied there
        self.assertNotIn(there["ne"], rows)      # a claim that was only carried is nobody's
        kept = playbook.parse(rows[there["sub"]]["analyst_comment"])
        self.assertEqual((kept["status"], kept["review"]), ("rejected", "run: the stack"))
        self.assertEqual(lead.board.problems, ["the old build still has claims, so its result is not finished"])
        # A worker claims the rejected function and dies: the reason is still there.
        held = playbook.claim_text("worker-3", kept["review"])
        lead.write(new, [playbook.entry(there["sub"], rows[there["sub"]]["analyst_comment"], held)])
        self.assertEqual(lead.release_stale(new, 3600)[1], set())     # a young claim stays
        self.assertEqual(lead.release_stale(new, 0)[1], {"worker-3", "worker-9"})
        self.assertNotIn(there["and"], lead.notes(new))
        self.assertEqual(playbook.parse(lead.notes(new)[there["sub"]]["analyst_comment"]),
                         {"status": "rejected", "review": "run: the stack"})


if __name__ == "__main__":
    if not (TARGET / "reb-api").is_file():
        sys.exit(f"no reb-api in {TARGET}; run make origin-trace-backend")
    unittest.main()
