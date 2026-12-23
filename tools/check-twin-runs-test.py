#!/usr/bin/env python3
"""Offline checks of the twin-run fixture and judge; no browser runs.

The fixture page runs in Node.js and must compute the token this repository's
Python model of its program computes. The judge gets observations built here and
must give each kind of difference its class, in both directions.
"""

from __future__ import annotations

import copy
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import unittest

from live_acceptance.evidence import Api
from twin_runs import dom, fixture
from twin_runs.judge import DIFFER, SAME, UNPROVEN, judge
from twin_runs.live import Outcome
from twin_runs.observation import losses, without_port

TOOLS = Path(__file__).resolve().parent
ON = {"category_mask": 4095, "complete_recording": False, "js_dispatch_sites_sha256": None,
      "captures": {"request_content": True, "canvas_images": True, "wasm_dispatch": True}}
LOW = {**ON, "captures": {**ON["captures"], "wasm_dispatch": False}}
LOST = [{"code": "queue_drops", "count": "3", "message": ""}]
CLOCKS, COUNTS = ["$.timings"], ["$.steps"]


def run(name: str, configuration: dict, *, elapsed: float = 1.0, token: str = "good", steps: int = 9,
        extra: tuple[str, ...] = ()) -> dict:
    """One observation of a page that loads a script, then posts a report."""
    def request(index: int, method: str, path: str, sent: object = None) -> dict:
        text = json.dumps(sent)
        return {"evidence": {"session_id": name, "process_id": 1, "sequence_number": str(index),
                             "request_id": str(index)},
                "method": method, "host": "127.0.0.1", "path": path, "query": None, "type": "xhr", "status": 200,
                "sent": {"length": len(text), "sha256": f"sha of {text}", "artifact_id": "5", "json": sent}
                if sent else {"length": 0, "sha256": None, "artifact_id": "0"},
                "response_sha256": f"answer of {path}", "started_ns": index * 1000,
                "ended_ns": index * 1000 + 500}

    paths = ["/index.html", "/vm.js", *extra]
    requests = [request(index, "GET", path) for index, path in enumerate(paths)]
    requests.append(request(len(paths), "POST", "/report", {
        "token": token, "steps": steps, "timings": {"js_ms": elapsed, "laps": [elapsed, elapsed]}}))
    script = {"session_id": name, "process_id": 2, "sequence_number": "7"}
    return {"directory": f"/{name}", "configuration": configuration, "completeness": "unproven", "losses": [],
            "requests": requests, "scripts": [{"sha256": "vm", "kind": "script", "evidence": script}],
            "artifacts": [{"sha256": "vm", "kind": "javascript", "origin": "network_response",
                           "evidence": {"session_id": name, "artifact_id": "3"}}]}


def classes(report: dict) -> dict[str, str]:
    return {item.get("field") or item["kind"]: item["class"] for item in report["differences"]}


class Judge(unittest.TestCase):
    def setUp(self):
        self.low = run("low", LOW)
        self.controls = [run("c1", LOW, elapsed=1.1), run("c2", LOW, elapsed=0.9)]

    def test_a_slower_run_is_the_same_run(self):
        report = judge(self.low, run("high", ON, elapsed=80.0), self.controls)
        self.assertEqual(report["verdict"], SAME, report)
        self.assertEqual(set(classes(report).values()), {"expected"})
        self.assertIn("$.timings.js_ms", " ".join(report["notes"]))

    def test_another_token_differs_and_names_its_evidence(self):
        report = judge(self.low, run("high", ON, elapsed=80.0, token="other"), self.controls)
        self.assertEqual(report["verdict"], DIFFER)
        found = [item for item in report["differences"] if item["class"] == "unexplained"]
        self.assertEqual([item["field"] for item in found], ["$.token"])
        self.assertEqual((found[0]["low"]["session_id"], found[0]["high"]["session_id"]), ("low", "high"))

    def test_an_added_and_a_missing_request_differ(self):
        for pair in ((self.low, run("high", ON, extra=("/decoy",))), (run("high", ON, extra=("/decoy",)), self.low)):
            report = judge(*pair, self.controls, CLOCKS)
            self.assertEqual(report["verdict"], DIFFER)
            self.assertIn(classes(report).get("request_added", classes(report).get("request_missing")),
                          {"unexplained"})

    def test_without_a_control_nothing_is_blamed_on_capture(self):
        report = judge(self.low, run("high", ON, token="other", extra=("/decoy",)), [])
        self.assertEqual(report["verdict"], UNPROVEN)
        self.assertNotIn("unexplained", classes(report).values())

    def test_two_equal_runs_need_no_control(self):
        self.assertEqual(judge(self.low, run("high", ON), [])["verdict"], SAME)

    def test_what_a_lossy_run_lacks_is_unproven_and_what_it_has_is_not(self):
        lossy = {**run("high", ON), "losses": LOST}
        low = run("low", LOW, extra=("/twice",))
        controls = [run("c1", LOW, extra=("/twice",))]
        self.assertEqual(judge(low, lossy, controls)["verdict"], UNPROVEN)
        lossy = {**run("high", ON, extra=("/decoy",)), "losses": LOST}
        report = judge(self.low, lossy, self.controls)
        self.assertEqual(report["verdict"], DIFFER)
        self.assertIn("lost records", " ".join(report["notes"]))

    def test_a_lost_path_record_is_not_two_requests(self):
        high = {**run("high", ON), "losses": LOST}
        high["requests"][1]["path"] = None
        report = judge(self.low, high, self.controls)
        self.assertEqual(report["verdict"], UNPROVEN)
        self.assertEqual({classes(report)[kind] for kind in ("request_added", "request_missing")}, {"unproven"})

    def test_a_missing_body_or_end_record_is_not_another_behavior(self):
        for field, value, kind in (("sent", None, "request_body"), ("status", "pending", "status")):
            high = run("high", ON)
            high["requests"][-1][field] = value
            report = judge(self.low, high, self.controls)
            self.assertEqual((report["verdict"], classes(report)[kind]), (UNPROVEN, "unproven"))
        high["requests"][-1]["status"] = 500
        self.assertEqual(judge(self.low, high, self.controls)["verdict"], DIFFER)

    def test_a_number_needs_the_caller_to_say_what_it_is(self):
        high = run("high", ON, steps=10)
        self.assertEqual(judge(self.low, high, self.controls)["verdict"], UNPROVEN)
        self.assertEqual(judge(self.low, high, self.controls, CLOCKS, COUNTS)["verdict"], DIFFER)
        self.assertEqual(judge(self.low, high, self.controls, ["$.steps"])["verdict"], SAME)
        # A prefix names whole path segments.
        self.assertEqual(judge(self.low, high, self.controls, ["$.step"])["verdict"], UNPROVEN)

    def test_a_run_without_request_content_is_still_judged_on_requests(self):
        def metadata(name: str, configuration: dict, **arguments) -> dict:
            made = run(name, {**configuration, "captures": {"request_content": False}}, **arguments)
            for request in made["requests"]:
                request["path"] = request["response_sha256"] = None
                request["sent"].pop("json", None)
            return made

        # The low run may be the one that kept content, with controls of either capture.
        self.assertEqual(judge(self.low, metadata("high", ON, elapsed=80.0), self.controls)["verdict"], SAME)
        self.assertEqual(judge(self.low, metadata("high", ON, extra=("/decoy",)), self.controls)["verdict"], DIFFER)
        low, control = metadata("low", LOW), metadata("c1", LOW, elapsed=2.0)
        self.assertEqual(judge(low, run("high", ON, elapsed=80.0), [control])["verdict"], SAME)
        self.assertEqual(judge(low, run("high", ON, extra=("/decoy",)), [control])["verdict"], DIFFER)

    def test_only_requests_that_never_overlapped_have_an_order(self):
        def swapped(length: int) -> dict:
            high = run("high", ON)
            first, second = high["requests"][:2]
            for request, start in ((first, 1000), (second, 0)):
                request["started_ns"], request["ended_ns"] = start, start + length
            return judge(self.low, high, self.controls, CLOCKS)

        self.assertEqual(swapped(1500)["verdict"], SAME)
        report = swapped(500)
        self.assertEqual(report["verdict"], DIFFER)
        found = [item for item in report["differences"] if item["kind"] == "request_order"]
        self.assertEqual([(item["low"]["path"], item["low_after"]["path"]) for item in found],
                         [("/vm.js", "/index.html")])

    def test_a_script_is_compared_by_its_bytes(self):
        high = run("high", ON)
        high["scripts"].append({"sha256": "made at run time", "kind": "eval", "evidence": {"session_id": "high"}})
        self.assertEqual(judge(self.low, high, self.controls, CLOCKS)["verdict"], DIFFER)
        # A page that builds a new script in every run says nothing by building one here.
        for index, varying in enumerate((self.low, *self.controls)):
            varying["scripts"].append({"sha256": f"nonce {index}", "kind": "eval", "evidence": {}})
        self.assertEqual(judge(self.low, high, self.controls, CLOCKS)["verdict"], SAME)

    def test_a_session_that_kept_nothing_proves_nothing(self):
        floor = {**run("floor", {**LOW, "category_mask": 1}), "requests": [], "scripts": [], "artifacts": []}
        self.assertEqual(judge(floor, run("high", ON), [])["verdict"], UNPROVEN)

    def test_a_control_must_run_under_one_of_the_two_captures(self):
        with self.assertRaisesRegex(ValueError, "no control"):
            judge(self.low, run("high", ON), [run("c", {**ON, "category_mask": 1280})])

    def test_the_inputs_are_left_alone(self):
        before = copy.deepcopy((self.low, self.controls))
        judge(self.low, run("high", ON, token="other"), self.controls)
        self.assertEqual(before, (self.low, self.controls))


class Reading(unittest.TestCase):
    def test_a_closed_sampling_window_is_no_loss_and_a_real_drop_is(self):
        gap = {"code": "named_gap", "certainty": "loss", "category": "vm", "count": "1"}
        drops = {"code": "broker_queue_drops", "certainty": "loss", "count": "1"}
        self.assertEqual(losses([gap]), [])
        self.assertEqual([loss["count"] for loss in losses([gap, drops])], ["1"])
        self.assertEqual(len(losses([{**gap, "category": "network"}])), 1)
        self.assertEqual(losses([{**drops, "certainty": "exclusion"}]), [])

    def test_hosts_compare_without_their_port(self):
        self.assertEqual([without_port(host) for host in ("127.0.0.1:80", "a.example", "[::1]:80", "[::1]")],
                         ["127.0.0.1", "a.example", "[::1]", "[::1]"])

    def test_a_page_the_scan_budget_cut_is_followed(self):
        """A large store answers pages that hold no match before the page that does."""
        pages = {"0": ([1], True, "10"), "10": ([], True, "20"), "20": ([2], False, "30")}

        class Paged(Api):
            def get(self, path, **params):
                items, cut, following = pages[params["after"]]
                return {path.rsplit("/", 1)[1]: items,
                        "query": {"limited": False, "budget_exhausted": cut, "next_after": following}}

        self.assertEqual(Paged("http://127.0.0.1", "x").events("request_body"), [1, 2])
        self.assertEqual(Paged("http://127.0.0.1", "x").artifacts(), [1, 2])


NODE = """
const fs = require('node:fs'), vm = require('node:vm');
const {source, page, worker, wasm, program, slow} = JSON.parse(fs.readFileSync(0, 'utf8'));
const asked = [];
globalThis.fetch = async (url, options) => {
  asked.push(url);
  if (url.endsWith('/report')) { console.log(JSON.stringify({asked, ...JSON.parse(options.body)})); return new Response('ok'); }
  if (url.endsWith('.wasm')) return new Response(Buffer.from(wasm, 'hex'), {headers: {'Content-Type': 'application/wasm'}});
  return new Response(url.endsWith('decoy.json') ? '{"token": "decoy"}' : JSON.stringify(program));
};
globalThis.Worker = class {
  constructor(url) { asked.push(url); }
  postMessage(data) {
    const scope = vm.createContext({onmessage: null, WebAssembly, Int32Array, performance, postMessage: answer => this.onmessage({data: answer})});
    vm.runInContext(worker, scope);
    scope.onmessage({data});
  }
  terminate() {}
};
if (slow) {
  // The page's third timed loop, the Wasm one, takes 1,000 ms by this clock.
  let reads = 0;
  performance.now = () => { reads++; return reads * 0.05 + (reads > 43 ? (reads - 43) * 50 : 0); };
}
vm.runInThisContext(source);
vm.runInThisContext(page);
"""


@unittest.skipUnless(shutil.which("node"), "Node.js is not installed")
class Page(unittest.TestCase):
    def execute(self, watchful: bool, slow: bool = False) -> dict:
        html = fixture.page(watchful)
        script = html.rsplit("<script>\n", 1)[1].split("</script>")[0]
        given = {"source": fixture.VM_SOURCE, "page": script, "worker": fixture.WORKER_SOURCE,
                 "wasm": fixture.module().hex(),
                 "program": fixture.PROGRAM, "slow": slow}
        done = subprocess.run(["node", "-e", NODE], input=json.dumps(given), capture_output=True, text=True,
                              timeout=60, check=False)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_both_interpreters_compute_what_the_model_computes(self):
        report = self.execute(False)
        self.assertEqual((report["token"], report["steps"], report["path"]),
                         (fixture.expected_token(), fixture.EXPECTED_STEPS, "open"))

    def test_only_the_watchful_page_reacts_to_a_slow_loop(self):
        self.assertEqual(self.execute(False, slow=True)["path"], "open")
        report = self.execute(True, slow=True)
        self.assertEqual((report["path"], report["token"]), ("decoy", "decoy"))
        self.assertIn("/twin/decoy.json", report["asked"])

    def test_the_site_file_names_the_switch(self):
        site = json.loads(fixture.dispatch_sites())["sites"][0]
        self.assertTrue(fixture.VM_SOURCE[site["anchor_offset"]:].startswith("switch ("))


class Dom(unittest.TestCase):
    """The pages of measure-dom-cost.py need a browser; what surrounds them does not."""

    def test_the_table_has_medians_and_ratios_in_the_order_of_the_page(self):
        def outcome(state: str, index: int, small: float, large: float) -> Outcome:
            report = {"calls": {"100": {"no call": small}, "2000": {"no call": large}}, "token": "calls"}
            return Outcome(state, dom.DOM, index, report)

        outcomes = [outcome("none", index, 0.5 * index, 1) for index in range(3)]
        outcomes += [outcome("light", 0, 1, 40), Outcome("light", dom.DOM, 1, error="no report")]
        self.assertEqual(dom.table(outcomes, dom.DOM)[1:], [
            "| What | Elements | none (n=3) | light (n=1) |",
            "| --- | --- | ---: | ---: |",
            "| `no call` | 100 | 0.5 | 1 (x2.00) |",
            "| `no call` | 2,000 | 1 | 40 (x40.00) |"])
        self.assertEqual(dom.table(outcomes, dom.WHOLE), [f"{dom.WHOLE}: no run"])

    @unittest.skipUnless(shutil.which("node"), "Node.js is not installed")
    def test_the_scripts_of_both_pages_are_javascript(self):
        for html in (dom.dom_page(60), dom.whole_page()):
            scripts = re.findall(r"<script>\n(.*?)</script>", html, re.S)
            self.assertTrue(scripts)
            done = subprocess.run(["node", "--check", "-"], input="\n".join(scripts), capture_output=True, text=True,
                                  timeout=60, check=False)
            self.assertEqual(done.returncode, 0, done.stderr)


class Entry(unittest.TestCase):
    def test_no_browser_and_no_backend_are_said(self):
        live = subprocess.run([sys.executable, str(TOOLS / "check-twin-runs.py"), "--brave", "/nonexistent",
                               "--output", "/nonexistent/out"], capture_output=True, text=True, check=False)
        self.assertEqual((live.returncode, live.stderr[:12]), (2, "UNAVAILABLE:"))
        cost = subprocess.run([sys.executable, str(TOOLS / "measure-dom-cost.py"), "--brave", "/nonexistent",
                               "--output", "/nonexistent/out"], capture_output=True, text=True, check=False)
        self.assertEqual((cost.returncode, cost.stderr[:12]), (2, "UNAVAILABLE:"))
        tool = subprocess.run([sys.executable, str(TOOLS / "twin-runs.py"), "a", "b", "--backend", "/nonexistent"],
                              capture_output=True, text=True, check=False)
        self.assertEqual((tool.returncode, tool.stderr[:12]), (2, "UNAVAILABLE:"))

    def test_every_configuration_row_is_named_once(self):
        rows = json.loads((TOOLS / "twin_runs/configurations.json").read_text())
        self.assertEqual(len({row["name"] for row in rows}), len(rows))
        self.assertEqual(sum(bool(row.get("low")) for row in rows), 1)
        self.assertIn("--complete-recording", next(row for row in rows if row["name"] == "complete")["arguments"])


if __name__ == "__main__":
    unittest.main(verbosity=1)
