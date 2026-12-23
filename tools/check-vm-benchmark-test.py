#!/usr/bin/env python3
"""The VM benchmark's scorer and corpus, without a browser, the network or a downloaded tool."""

from __future__ import annotations

import base64
import contextlib
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from unittest import mock

from agent_swarm import owned_vm
from vm_benchmark import arrays, capture, corpus, kit, node, score, sealed, words
from vm_benchmark.serve import Server


def answer_file(cases: dict) -> str:
    return json.dumps({"version": 1, "solver": "test", "cases": cases})


def names_by_shape() -> str:
    """What a solver of c10 has to write: each handler found by its shape, whatever the names are."""
    shapes = {word.split("|")[0]: bodies for word, bodies in arrays.OPS.values()}
    return """function recovered_names(script) {
      const keep = "function var if Math imul floor push pop length charCodeAt".split(" ");
      const shape = (body) => { const seen = []; return body.replace(/(?<![\\w$])[A-Za-z_]\\w*/g,
        (name) => keep.includes(name) ? name : (seen.includes(name) || seen.push(name), "_" + seen.indexOf(name))); };
      const known = {};
      for (const [word, bodies] of Object.entries(SHAPES))
        for (const body of bodies) known[shape("function(m){" + body + "}")] = word;
      const table = script.split("var T=[")[1].split("];\\nvar C=")[0].split(",\\n");
      return Object.fromEntries(table.map((body, number) => [number, known[shape(body)]]));
    }""".replace("SHAPES", json.dumps(shapes, separators=(",", ":")))


def perfect(case: corpus.Case) -> dict:
    answer = corpus.answer_of(case)
    given = {"program": corpus.source(case).replace("function p(input)", "function recovered(input, env)")}
    if "builds" in answer:
        return given | {"names": names_by_shape()}
    if "unseen" in answer:
        given["unseen"] = [[offset, offset] for offset in answer["unseen"]]
    return given | {"handlers": {number: handler["words"][0]
                                 for number, handler in answer["handlers"].items() if handler["ran"]}}


def wrong(case: corpus.Case) -> dict:
    answer = corpus.answer_of(case)
    given = {"program": "function recovered() { return 'something sure of itself'; }"}
    if "builds" in answer:
        return given | {"names": "function recovered_names() { return Object.fromEntries("
                                 "Array.from({length: 99}, (_, n) => [n, 'swap'])); }"}
    if "unseen" in answer:      # claims everything the run did execute
        ran = {line["offset"] for line in answer["instructions"]} - set(answer["unseen"])
        given["unseen"] = [[offset, offset] for offset in ran]
    return given | {"handlers": {number: next(word for word in words.VOCABULARY if word not in handler["words"])
                                 for number, handler in answer["handlers"].items() if handler["ran"]}}


class Corpus(unittest.TestCase):
    def test_every_answer_follows_from_its_program(self):
        self.assertEqual({path.stem for path in corpus.ANSWERS.glob("*.json")}, set(corpus.BY_ID))
        for case in corpus.CASES:
            with self.subTest(case.id):
                answer = corpus.answer_of(case)
                pairs = [[test["input"], test["env"]] for test in answer["tests"]]
                self.assertEqual(pairs, corpus.inputs(case))
                self.assertEqual([test["output"] for test in answer["tests"]], corpus.expected(case, pairs))
                self.assertEqual(answer["program"], case.program)
                ran = {number for number, handler in answer["handlers"].items() if handler["ran"]}
                self.assertGreaterEqual(len(ran), 10)
                self.assertLessEqual(ran, {str(line["opcode"]) for line in answer["instructions"]})
                for handler in answer["handlers"].values():
                    self.assertTrue(all(map(words.known, handler["words"])), handler)
                self.assertTrue(answer["dispatcher"])

    def test_a_check_is_not_won_by_always_saying_no(self):
        outputs = [test["output"] for test in corpus.answer_of(corpus.BY_ID["c5"])["tests"]]
        self.assertEqual(outputs.count("yes"), outputs.count("no"))

    def test_the_two_orders_are_one_program_with_other_numbers(self):
        first, second = (corpus.answer_of(corpus.BY_ID[name]) for name in ("c2", "c3"))
        self.assertEqual([line["name"] for line in first["instructions"]],
                         [line["name"] for line in second["instructions"]])
        self.assertNotEqual([line["opcode"] for line in first["instructions"]],
                            [line["opcode"] for line in second["instructions"]])

    def test_the_array_cases_are_what_the_builder_makes(self):
        for case in corpus.CASES:
            if case.machine != "array":
                continue
            with self.subTest(case.id):
                self.assertEqual(json.loads(json.dumps(corpus.array_answer(case))), corpus.answer_of(case))
                pairs = corpus.inputs(case)
                run = node.run(corpus.array_build(case, 0)[0].script, "p", pairs)
                self.assertEqual([result["output"] for result in run], corpus.expected(case, pairs))

    def test_the_sealed_machine_computes_its_reference_and_its_answer(self):
        case = corpus.BY_ID["c12"]
        answer = corpus.answer_of(case)
        self.assertEqual(json.loads(json.dumps(corpus.sealed_answer(case))), answer)
        with tempfile.TemporaryDirectory() as folder:
            pages = Path(folder)
            corpus.sealed_answer(case, pages)
            key = json.loads((pages / "c12.key.json").read_text())
            self.assertNotIn(str(key["seal"]), "".join((pages / "c12" / name).read_text()
                                                       for name in ("program.js", "main.js", "index.html")))
            words = (pages / "c12/program.js").read_text().split("=", 1)[1].strip(" ;\n")
            tests = answer["tests"][:3] + answer["tests"][-3:]      # short and long inputs
            script = corpus.MAIN.replace("(async () => {", "const run = async (demo) => {").replace(
                "})();", "};")
            node_script = f"""const fs = require("node:fs"), window = {{program: {words}}};
              const navigator = {{hardwareConcurrency: 6}}, got = [];
              const send = (_, output) => got.push(output);
              const fetch = async (url) => url.startsWith("/key")
                ? {{json: async () => ({{t: ({key["seal"]} - 6 * {key["factor"]}) >>> 0}})}} : url;
              WebAssembly.instantiateStreaming = async (_, imports) => WebAssembly.instantiate(
                fs.readFileSync({json.dumps(str(pages / "c12/vm.wasm"))}), imports);
              {script}
              (async () => {{ for (const demo of {json.dumps([test["input"] for test in tests])}) await run(demo);
                console.log(JSON.stringify(got)); }})();"""
            done = subprocess.run(["node", "-e", node_script], capture_output=True, text=True, check=True, timeout=60)
        self.assertEqual(json.loads(done.stdout), [test["output"] for test in tests])

    def test_the_bytes_of_the_sealed_program_do_not_name_their_handlers(self):
        answer = corpus.answer_of(corpus.BY_ID["c12"])
        numbers: dict[int, set] = {}
        for line in answer["instructions"]:
            numbers.setdefault(line["opcode"], set()).add(line["stored"] % len(answer["handlers"]))
        self.assertTrue(any(len(found) > 1 for found in numbers.values()))
        self.assertGreaterEqual(len(answer["handlers"]), 90)
        self.assertGreaterEqual(sum(handler["ran"] for handler in answer["handlers"].values()), 35)
        self.assertGreater(len(answer["unseen"]), 8)

    def test_nothing_in_an_array_page_names_a_handler(self):
        script = corpus.array_build(corpus.BY_ID["c9"], 0)[0].script
        for name in ("push", "load", "store"):
            self.assertNotIn(f'"{name}"', script)
        ran = [h["name"] for h in corpus.answer_of(corpus.BY_ID["c9"])["handlers"].values() if h["ran"]]
        self.assertGreater(len(ran), len(set(ran)), "no operation is spelled two ways")
        self.assertTrue([name for name in ran if "+" in name], "no handler does two things")

    def test_the_numbers_of_one_load_are_wrong_for_the_next(self):
        answer = corpus.answer_of(corpus.BY_ID["c10"])
        first = {number: handler["words"][0] for number, handler in answer["handlers"].items() if handler["ran"]}
        for build in answer["builds"]:
            tally = score.handlers(build, first)
            self.assertLess(tally.right, tally.wrong + tally.blank)

    def test_the_untaken_branch_needs_long_inputs(self):
        case = corpus.BY_ID["c11"]
        answer = corpus.answer_of(case)
        self.assertLessEqual(len(answer["demo"]["input"]), arrays.LIMIT)
        self.assertEqual(sum(len(test["input"]) > arrays.LIMIT for test in answer["tests"]), corpus.TESTS // 2)
        self.assertGreater(len(answer["unseen"]), 30)

    def test_our_own_machine_computes_its_reference(self):
        case = corpus.BY_ID["c8"]
        machine = owned_vm.build()
        program, listing = corpus.assemble(corpus.CONTROL, machine.opcodes)
        self.assertEqual(listing, corpus.answer_of(case)["instructions"])
        tests = corpus.answer_of(case)["tests"][:6]
        script = f"""
          const bytes = Buffer.from("{base64.b64encode(machine.wasm).decode()}", "base64");
          const words = {json.dumps(program)};
          console.log(JSON.stringify({json.dumps([test["input"] for test in tests])}.map((input) => {{
            let view, output;
            const report = () => {{ output = view.getUint32(20, true); }};
            const {{exports}} = new WebAssembly.Instance(new WebAssembly.Module(bytes), {{page: {{report}}}});
            view = new DataView(exports.memory.buffer);
            view.setUint32(0, 4096, true); view.setUint32(4, 1024, true); view.setUint32(64, Number(input), true);
            words.forEach((word, i) => view.setUint32(4096 + 4 * i, word, true));
            exports.run();
            return String(output);
          }})));"""
        done = subprocess.run(["node", "-e", script], capture_output=True, text=True, check=True, timeout=60)
        self.assertEqual(json.loads(done.stdout), [test["output"] for test in tests])

    def test_the_downloads_are_pinned_and_none_is_committed(self):
        lock = json.loads((corpus.HERE / "deps/package-lock.json").read_text())
        packages = {name: entry for name, entry in lock["packages"].items() if name}
        self.assertTrue(packages)
        for name, entry in packages.items():
            self.assertTrue(entry["integrity"].startswith("sha512-"), name)
        self.assertFalse([path for path in corpus.HERE.rglob("*") if path.name == "node_modules"
                          or path.suffix in (".wasm", ".tgz", ".gz")])


class Scorer(unittest.TestCase):
    def result(self, cases: dict, captures: Path | None = None, every: bool = False) -> dict:
        return score.score(score.load(answer_file(cases)), captures, every)

    def test_a_perfect_answer(self):
        total = self.result({case.id: perfect(case) for case in corpus.CASES})["total"]
        self.assertEqual((total["handlers"].score, total["program"].score), (1.0, 1.0))
        self.assertEqual(total["handlers"].wrong + total["program"].wrong, 0)

    def test_blank_beats_confidently_wrong(self):
        empty = self.result({}, every=True)["total"]
        sure = self.result({case.id: wrong(case) for case in corpus.CASES})["total"]
        self.assertEqual((empty["unseen"].score, empty["unseen"].right), (0.0, 0))
        self.assertLess(sure["unseen"].score, 0)
        for part in ("handlers", "program"):
            self.assertEqual((empty[part].score, empty[part].right, empty[part].wrong), (0.0, 0, 0))
            self.assertEqual(sure[part].score, -1.0)

    def test_only_the_answered_cases_are_counted_unless_all_are_asked_for(self):
        answered = {"c1": perfect(corpus.BY_ID["c1"])}
        one = self.result(answered)
        self.assertEqual((list(one["cases"]), one["total"]["program"].total), (["c1"], corpus.TESTS))
        self.assertIn(f"total over 1 of {len(corpus.CASES)} cases", score.show(one))
        every = self.result(answered, every=True)
        self.assertEqual(every["total"]["program"].blank, corpus.TESTS * (len(corpus.CASES) - 1))

    def test_a_word_the_key_cannot_tell_apart_also_counts(self):
        call = next(n for n, h in corpus.answer_of(corpus.BY_ID["c2"])["handlers"].items() if h["name"] == "FUNC_ARRAY_CALL")
        self.assertLessEqual({"call", "host_call"}, set(corpus.answer_of(corpus.BY_ID["c2"])["handlers"][call]["words"]))

    def test_a_compare_that_jumps_when_it_fails_may_be_named_either_way(self):
        for name, operation in (("c9", "lt+jz"), ("c12", "lt_u+jz")):
            found = [h for h in corpus.answer_of(corpus.BY_ID[name])["handlers"].values()
                     if h["name"] == operation and h["ran"]]
            self.assertEqual(len(found), 1, name)
            self.assertEqual(set(found[0]["words"]), {"compare_lt+jump_if", "compare_ge+jump_if"})
        self.assertNotIn("jump_if", sealed.accepted("lt_u+jz"))
        self.assertEqual(words.or_inverse(["add", "jump_if"]), ["add", "jump_if"])

    def test_the_jump_a_lua_test_takes_with_it_is_not_counted(self):
        for name, ran in (("c5", False), ("c6", True)):
            jumps = [h for h in corpus.answer_of(corpus.BY_ID[name])["handlers"].values() if h["name"] == "JMP"]
            self.assertEqual(jumps[0]["ran"], ran, name)

    def test_a_program_that_declines_is_blank_and_one_that_throws_is_wrong(self):
        answer = corpus.answer_of(corpus.BY_ID["c1"])
        self.assertEqual(score.program(answer, "function recovered() {}").blank, corpus.TESTS)
        for code in ("function recovered() { throw 1; }", "not javascript (",
                     "function other() {}"):
            self.assertEqual(score.program(answer, code).wrong, corpus.TESTS, code)

    def test_the_answer_cannot_unpack_a_machine_it_carries(self):
        for code in ("function recovered() { return eval('1'); }",
                     "function recovered() { return Function('return 1')(); }",
                     "function recovered() { return TextEncoder.constructor('return 1')(); }",
                     "function recovered() { return new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0])); }"):
            self.assertEqual(node.run(code, "recovered", [["", {}]]), [{"error": True}], code)

    def test_a_program_over_the_limit_is_not_run_and_costs_only_itself(self):
        right = perfect(corpus.BY_ID["c1"])
        code = right["program"] + "\n//"
        for length, blank in ((score.CODE_LIMIT, 0), (score.CODE_LIMIT + 1, corpus.TESTS)):
            result = self.result({"c1": {**right, "program": code.ljust(length, "x")}, "c2": perfect(corpus.BY_ID["c2"])})
            self.assertEqual((result["cases"]["c1"]["program"].blank, result["cases"]["c1"]["program"].wrong), (blank, 0))
            self.assertEqual("not run: 4,001 characters, the limit is 4,000" in score.show(result), blank > 0)
            self.assertEqual((result["cases"]["c1"]["handlers"].score, result["cases"]["c2"]["program"].score), (1.0, 1.0))

    def test_a_function_that_names_handlers_may_be_long(self):
        right = perfect(corpus.BY_ID["c10"])
        long = right["names"] + "\n//" + "x" * (3 * score.CODE_LIMIT)
        self.assertEqual(self.result({"c10": {**right, "names": long}})["cases"]["c10"]["handlers"].score, 1.0)

    def test_the_brief_lists_what_an_answer_may_use(self):
        brief = (corpus.HERE / "SOLVER.md").read_text()
        listed = re.findall(r"`(\w+)`", re.search(r"the language there are only (.*?)\.", brief, re.S)[1])
        given = node.run("""function recovered() { return Object.getOwnPropertyNames(globalThis).filter((name) =>
            typeof globalThis[name] === "function" && !(globalThis[name] instanceof Function)).sort().join(); }""", "recovered", [["", {}]])
        self.assertEqual(given, [{"output": ",".join(sorted(listed))}])
        missing = re.findall(r"`(\w+)`", re.search(r"is\nthere: no (.*?)\.", brief, re.S)[1])
        used = """const btoa = (text) => "its own " + text;
          function recovered(input, env) {
            const bytes = structuredClone(new TextEncoder().encode(input));
            return [Array.from(bytes), atob("aGk="), btoa("hi"), new TextDecoder().decode(new Uint8Array([195, 169])),
                    new URL("/a?b=1", "https://a.test").search, new URLSearchParams({b: input}), MISSING.filter((name) => name in globalThis)].join("|");
          }""".replace("MISSING", json.dumps(missing))
        self.assertEqual(node.run(used, "recovered", [["\u00e9", {}]]),
                         [{"output": "195,169|hi|its own hi|\u00e9|?b=1|b=%C3%A9|"}])

    def test_an_answer_gets_no_file(self):
        result = node.run("function f() { return process.mainModule.require('fs').readFileSync('/etc/hosts'); }",
                          "f", [["", {}]])
        self.assertEqual(result, [{"error": True}])

    def test_claiming_that_everything_was_unobserved_is_not_rewarded(self):
        answer = corpus.answer_of(corpus.BY_ID["c11"])
        self.assertLess(score.unseen(answer, [[0, 10_000]]).score, 0)
        self.assertEqual(score.unseen(answer, None).score, 0)

    def test_malformed_files_are_refused(self):
        for text in ("", "[]", "{}", '{"version":2,"cases":{}}', answer_file({"c99": {}}),
                     answer_file({"c1": {"handler": {}}}), answer_file({"c1": {"handlers": {"one": "add"}}}),
                     answer_file({"c1": {"handlers": {"01": "add"}}}), answer_file({"c1": {"handlers": []}}),
                     answer_file({"c1": {"program": 7}}), answer_file({"c1": {"capture": "yes"}}),
                     answer_file({"c10": {"names": {}}}), answer_file({"c11": {"unseen": [3]}}),
                     answer_file({"c11": {"unseen": [[1, "2"]]}})):
            with self.subTest(text), self.assertRaises(score.Malformed):
                score.load(text)

    def test_the_command_refuses_and_scores(self):
        tool = str(Path(__file__).with_name("vm-benchmark.py"))
        with tempfile.TemporaryDirectory() as folder:
            bad, good = Path(folder) / "bad.json", Path(folder) / "good.json"
            bad.write_text("{")
            good.write_text(answer_file({"c1": perfect(corpus.BY_ID["c1"])}))
            done = subprocess.run([sys.executable, tool, "score", str(bad)], capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stdout), (2, ""))
            done = subprocess.run([sys.executable, tool, "score", str(good)], capture_output=True, text=True,
                                  check=True)
            self.assertIn("score +1.00", done.stdout)

    def test_trust_is_judged_by_what_the_brief_tells_the_solver_to_read(self):
        with tempfile.TemporaryDirectory() as folder:
            records = Path(folder)
            for name, verdict in (("c1", "complete"), ("c2", "complete_with_named_exclusions"), ("c3", "incomplete"),
                                  ("c4", "unproven")):
                (records / f"{name}.json").write_text(json.dumps({"recorder": True, "completeness": verdict}))
            # A record of before, which holds the recorder's own verdict only.
            (records / "c5.json").write_text(json.dumps({"recorder": True, "verdict": "complete"}))
            names = ("c1", "c2", "c3", "c4", "c5", "c6")

            def judged(answer: str) -> list[str]:
                rows = self.result({name: {"capture": answer} for name in names}, records)["cases"]
                return [rows[name]["capture"] for name in names]
            unknown = [score.NOT_MEASURABLE] * 2
            self.assertEqual(judged("trustworthy"), ["right", "right", "wrong", "wrong", *unknown])
            self.assertEqual(judged("not_trustworthy"), ["wrong", "wrong", "right", "right", *unknown])
            self.assertEqual(self.result({}, records, every=True)["cases"]["c1"]["capture"], "blank")
        brief = (corpus.HERE / "SOLVER.md").read_text()
        for verdict in score.WHOLE:
            self.assertIn(f"`{verdict}`", brief)
        self.assertIn(score.NOT_MEASURABLE, score.show(self.result({})))


class Stored(unittest.TestCase):
    def test_a_session_is_copied_after_its_recording_was_checked(self):
        with tempfile.TemporaryDirectory() as temporary:
            stored = Path(temporary)
            # A launcher that checks a large recording for a moment after everything else has ended.
            command = "sleep 0.5; echo '{\"complete\": true}' > recording-verification.json"
            with subprocess.Popen(["sh", "-c", command], cwd=stored) as launcher:
                threading.Thread(target=launcher.wait, daemon=True).start()
                self.assertFalse(capture.ended(launcher.pid, 0))
                self.assertTrue(capture.ended(launcher.pid, 20))
            self.assertTrue((stored / "recording-verification.json").is_file())
            (stored / "recording-verification.json").unlink()
            with self.assertRaisesRegex(RuntimeError, "without a check"):
                capture.completeness(stored, recorded=True)

    def test_the_record_holds_what_the_session_itself_answers(self):
        with tempfile.TemporaryDirectory() as temporary:
            stored = Path(temporary)

            @contextlib.contextmanager
            def running(session, backend):
                self.assertEqual((session, backend.name), (stored, "origin-trace-backend"))
                yield None, stored / "research-ui.endpoint"

            def reb_api(*arguments, env):
                self.assertEqual(arguments, ("call", "get_session_completeness", "--endpoint-file",
                                             str(stored / "research-ui.endpoint")))
                return {"verdict": "unproven"}
            with mock.patch.object(capture.opened, "running", running), mock.patch.object(capture, "reb_api", reb_api):
                self.assertEqual(capture.completeness(stored, recorded=False), "unproven")


class Kit(unittest.TestCase):
    def test_the_folder_stands_alone_and_holds_no_answer(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            captures, binaries, to = root / "out", root / "bin", root / "kit"
            (captures / "solver/c2/session").mkdir(parents=True)
            binaries.mkdir()
            for name in kit.BINARIES:
                (binaries / name).write_text("")
            kit.kit(["c2"], captures, to, binaries)
            brief = (to / "SOLVER.md").read_text()
            self.assertIn(str(to), brief)
            self.assertNotIn("{", brief.split("## What you hand back")[0])
            self.assertNotIn(str(corpus.HERE.parents[1]), brief)
            self.assertTrue((to / "tools/vmre_kit/mcp.py").is_file())
            shown = subprocess.run([sys.executable, str(to / "tools/open-session.py"), "--help"], capture_output=True, check=True)
            self.assertIn(b"SESSION_FOLDER", shown.stdout)
            self.assertFalse([path for path in to.rglob("*") if path.name in ("corpus.py", "answers")
                              or path.name == "c2.json"])
            with self.assertRaisesRegex(RuntimeError, "not empty"):
                kit.kit(["c2"], captures, to, binaries)
        with self.assertRaisesRegex(RuntimeError, "outside the repository"):
            kit.kit(["c2"], Path("."), corpus.HERE / "kit")


class Page(unittest.TestCase):
    def test_the_fetched_value_and_the_browser_value_make_the_seal(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stderr(io.StringIO()):
            pages = Path(folder) / "c12"
            pages.mkdir()
            pages.with_name("c12.key.json").write_text(json.dumps({"seal": 5, "factor": 3}))
            server = Server(pages)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                answer = json.load(urllib.request.urlopen(server.url + "key?c=4", timeout=10))
                self.assertEqual((answer["t"] + 4 * 3) % 2**32, 5)
            finally:
                server.shutdown()
                server.server_close()

    def test_the_server_takes_only_the_result(self):
        with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stderr(io.StringIO()):
            (Path(folder) / "index.html").write_text("page")
            server = Server(Path(folder))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                self.assertTrue(server.url.startswith("http://127.0.0.1:"))
                self.assertEqual(urllib.request.urlopen(server.url, timeout=10).read(), b"page")
                urllib.request.urlopen(server.url + "collect", b'{"input":"a"}', timeout=10)
                with self.assertRaises(urllib.error.HTTPError):
                    urllib.request.urlopen(server.url + "other", b"{}", timeout=10)
                self.assertEqual(server.posted, [{"input": "a"}])
                with self.assertRaises(urllib.error.HTTPError):
                    urllib.request.urlopen(server.url + "key?c=8", timeout=10)
            finally:
                server.shutdown()
                server.server_close()


if __name__ == "__main__":
    unittest.main()
