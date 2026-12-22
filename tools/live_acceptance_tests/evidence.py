"""The case checks pass on evidence that matches the server, and fail on a difference."""

from __future__ import annotations

import contextlib
import http.client
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from live_acceptance import (bodies, cookies, debugger, driver, headers, limits, metadata, nostacks,
                             reserve, stacks, tabs, volume, wasm)
from live_acceptance.evidence import (Api, ApiError, Session, decode_request_body, decode_request_target,
                                      parse_header_block)
from live_acceptance.fixture import payload, sha256
from live_acceptance.pages import line_of, locate
from live_acceptance.report import Report
from live_acceptance.run import Run
from live_acceptance_tests.fake_backend import Builder, FakeBackend, frame
from live_acceptance_tests.support import INSTANCE, OPTIONS, fixture_for_all, header_values, request


class Evidence(unittest.TestCase):
    """The case checks pass on evidence that matches the server, and fail on a difference."""

    def setUp(self):
        self.backend = FakeBackend()
        self.build = Builder(self.backend)
        self.fx = fixture_for_all()
        self.report = Report("test")
        document = {"session_id": "1", "endpoint": self.backend.api.endpoint, "instance_id": INSTANCE,
                    "log_file": "/nonexistent/launch.log", "session_dir": "/nonexistent"}
        self.run_ = Run("content", self.fx, self.report, Session(document, self.backend.api), OPTIONS)
        quiet = contextlib.ExitStack()
        quiet.enter_context(contextlib.redirect_stdout(io.StringIO()))
        quiet.enter_context(contextlib.redirect_stderr(io.StringIO()))
        self.addCleanup(quiet.close)
        self.addCleanup(self.fx.stop)
        self.addCleanup(self.backend.stop)

    def statuses(self):
        return {line.case: line.status for line in self.report.lines}

    def get(self, path, **kwargs):
        return request(self.fx.port, path, **kwargs)

    def test_api_pages_rows_events_and_artifact_ranges(self):
        for index in range(1203):
            self.build.row(f"/r?i={index}")
        self.assertEqual([row["target"] for row in self.backend.api.rows()], [f"/r?i={i}" for i in range(1203)])
        self.backend.events = [{"type": "request_body", "process_id": 7, "request_id": str(i)} for i in range(7001)]
        self.assertEqual(len(self.backend.api.events("request_body")), 7001)
        self.assertEqual(len(self.backend.api.events("request_body", request_id="9")), 1)
        data = payload("big", 5 * 1024 * 1024 + 3)
        self.assertEqual(self.backend.api.content(self.backend.artifact("request_body", data)), data)
        with self.assertRaises(ApiError) as refused:
            Api(self.backend.api.endpoint, "another instance").rows()
        self.assertEqual((refused.exception.status, refused.exception.code), (409, "state_conflict"))

    def test_rows_are_read_after_the_index_caught_up(self):
        behind = {"complete": False, "indexed_end": "4", "store_end": "9"}
        self.backend.index = [behind, behind, *self.backend.index]
        driver.check_indexed(self.run_)
        self.assertEqual((self.report.lines, len(self.backend.index)), ([], 1))
        self.backend.index = [behind]
        with mock.patch.object(driver, "INDEX_SECONDS", 0):
            driver.check_indexed(self.run_)
        self.assertEqual((self.statuses(), self.report.lines[-1].detail),
                         ({"request index": "FAIL"}, "the request index is at byte 4 of 9"))

    def test_payload_decoders(self):
        row = self.build.row("/limits/blob", "POST")
        self.build.request_body(row, 12, b"abc", kind=3, flags=0x49)
        body = decode_request_body(self.backend.events[-1])
        self.assertEqual((body.state, body.kind, body.body_length, body.sha256, body.read),
                         ("not_captured_read_incomplete", 3, 3, None, True))
        self.build.request_body(row, 4, b"abc")
        body = decode_request_body(self.backend.events[-1])
        self.assertEqual((body.state, body.captured_length, body.sha256, body.read), ("captured", 3, sha256(b"abc"), False))
        target = b"/limits/graphql?query=" + b"q" * 200
        self.build.request_target(row, target)
        decoded = decode_request_target(self.backend.events[-1])
        self.assertEqual((decoded.length, decoded.retention, decoded.prefix), (len(target), "retained", target[:116]))
        self.assertEqual(parse_header_block(b"HTTP/1.1 200 OK\r\nA: 1\r\nB:  two \r\n\r\n"), [("A", "1"), ("B", "two")])

    def headers_evidence(self, mutate=None):
        for path in headers.HOPS:
            self.get(f"{path}?r=1", headers={"X-Reb-Probe": "one"})
        self.get("/headers/large?r=1")
        row = self.build.row("/headers/final?r=1")
        hops = []
        for index, path in enumerate(headers.HOPS):
            receipt = self.fx.receipts(path)[-1]
            sent = mutate(receipt.response_headers) if mutate and index == 1 else receipt.response_headers
            hops.append({"hop": index, "network_block_missing": None,
                         "request": [self.build.block("network", receipt.request.headers)],
                         "response": [self.build.block("browser", sent, receipt.status),
                                      self.build.block("network", sent, receipt.status)]})
        self.backend.answers[("/api/request-headers", row["root"]["request_id"])] = {"hops": hops}
        large = self.fx.receipts("/headers/large")[-1]
        row = self.build.row("/headers/large?r=1")
        self.backend.answers[("/api/request-headers", row["root"]["request_id"])] = {"hops": [{
            "hop": 0, "request": [], "response": [self.build.block("network", large.response_headers, 200)]}]}

    def test_headers_pass_when_equal_to_the_server(self):
        self.headers_evidence()
        headers.verify(self.run_)
        self.assertEqual(self.statuses(), {"headers across two redirect hops": "PASS",
                                           "200 KiB response header block": "PASS",
                                           "DevTools shows the same headers": "MANUAL"}, self.report.lines)

    def test_headers_fail_on_a_changed_value(self):
        self.headers_evidence(lambda sent: [(n, "changed" if n == "X-Reb-Hop" else v) for n, v in sent])
        headers.verify(self.run_)
        self.assertEqual(self.statuses()["headers across two redirect hops"], "FAIL")

    def cookie_evidence(self, broken=False):
        origin = f"http://localhost:{self.fx.port}"
        _, sent_same, _ = self.get("/cookies/set?r=same")
        jar = {c["name"]: c for c in map(cookies.parse_set_cookie, header_values(sent_same, "Set-Cookie"))}
        stored = {name: c for name, c in jar.items() if name != "srv_none_insecure"}
        stored["js_lax"] = {"name": "js_lax", "value": "from-script"}
        cookie_header = "; ".join(f"{name}={c['value']}" for name, c in stored.items())
        self.get("/cookies/echo?r=same", headers={"Cookie": cookie_header})
        self.get("/cookies/echo?r=cross", headers={"Cookie": "srv_none_secure=none-secure", "Origin": origin},
                 host="localhost")
        _, sent_cross, _ = self.get("/cookies/set?r=cross", headers={"Origin": origin}, host="localhost")
        self.get("/cookies/echo?r=after", headers={"Cookie": cookie_header})

        def received(lines, reasons_for):
            out = []
            for c in map(cookies.parse_set_cookie, lines):
                reasons = reasons_for(c["name"])
                out.append({"parsed": True, "name": c["name"], "value_sha256": sha256(c["value"].encode()),
                            "secure": c["secure"], "http_only": c["http_only"], "same_site": c["same_site"],
                            "blocked": bool(reasons), "exclusion_reasons": reasons})
            return [{"state": "captured", "artifact": "verified", "cookies": out}]

        def sent(names, blocked=()):
            listed = [{"parsed": True, "name": n, "value_sha256": sha256(stored[n]["value"].encode()),
                       "blocked": False, "exclusion_reasons": []} for n in names]
            listed += [{"parsed": True, "name": n, "value_sha256": sha256(stored[n]["value"].encode()),
                        "blocked": True, "exclusion_reasons": [reason]} for n, reason in blocked]
            return [{"state": "captured", "artifact": "verified", "cookies": listed}]

        lists = {
            "/cookies/set?r=same": {"received": received(
                header_values(sent_same, "Set-Cookie"),
                lambda n: ["samesite_none_insecure"] if n == "srv_none_insecure" else [])},
            "/cookies/set?r=cross": {"received": received(
                header_values(sent_cross, "Set-Cookie"), lambda _n: ["third_party_phaseout"])},
            "/cookies/echo?r=same": {"sent": sent(list(stored))},
            "/cookies/echo?r=cross": {"sent": sent(["srv_none_secure"] + (["srv_lax"] if broken else []),
                                                   [("srv_strict", "samesite_strict")])},
            "/cookies/echo?r=after": {"sent": sent(list(stored))},
        }
        for target, sides in lists.items():
            row = self.build.row(target)
            self.backend.answers[("/api/request-cookies", row["root"]["request_id"])] = {"hops": [{
                "hop": 0, "sent": sides.get("sent", []), "received": sides.get("received", []),
                "sent_missing": None, "received_missing": None}]}
        line, _ = locate(cookies.index_page(origin), cookies.JS_WRITE)
        self.backend.answers[("/api/cookie-provenance", "js_lax")] = {
            "script": [{"api": "document.cookie set",
                        "stack": {"frames": [frame(0, "/cookies/index.html", line + (1 if broken else 0))]}}],
            "sent_with": [{"name": "js_lax", "written_by_script": [{"process_id": 7, "sequence_number": "4"}]}]}

    def test_cookies_pass_when_lists_match_the_server(self):
        self.cookie_evidence()
        cookies.verify(self.run_)
        self.assertEqual(self.statuses(), {"sent, received and blocked match the server": "PASS",
                                           "JS write links to its script position": "PASS",
                                           "Secure and SameSite=None on HTTPS": "MANUAL"}, self.report.lines)

    def test_cookies_fail_on_a_cookie_the_server_never_got(self):
        self.cookie_evidence(broken=True)
        cookies.verify(self.run_)
        self.assertEqual(self.statuses()["sent, received and blocked match the server"], "FAIL")
        self.assertEqual(self.statuses()["JS write links to its script position"], "FAIL")

    def test_stack_depth_recursion_and_dedup(self):
        deep = self.build.row("/stacks/deep?r=1")
        self.build.stack(deep, [frame(i, url, line) for i, (url, line) in enumerate(stacks.expected_deep())],
                         total_depth=150, recorded=150, omitted=0)
        recursion = self.build.row("/stacks/recursion?r=1")
        kept = stacks.kept_frames(stacks.expected_recursion())
        self.build.stack(recursion, [frame(i, url, line) for i, (url, line) in enumerate(kept)],
                         total_depth=5000, recorded=1024, omitted=3976, omitted_after_index=511)
        digest = "d" * 64
        self.backend.artifact("stack", b"one stack", sha256=digest)
        for index in range(stacks.REPEATS):
            row = self.build.row(f"/stacks/repeat?i={index}")
            self.build.stack(row, [frame(0, "/stacks/repeat.js", 2)], digest=digest)
        stacks.verify(self.run_)
        statuses = self.statuses()
        self.assertEqual(statuses["150-frame stack through wrappers"], "PASS", self.report.lines)
        self.assertEqual(statuses["5,000-deep recursion"], "PASS", self.report.lines)
        self.assertEqual(statuses["one call site's stack sent once"], "PASS", self.report.lines)
        self.assertEqual(statuses["fetch from a Wasm import"], "FAIL")
        self.assertEqual(statuses["stacks match DevTools frame for frame"], "MANUAL")
        self.assertEqual(statuses["stack walk cost"], "MANUAL")

    def test_stack_with_a_wrong_line_or_a_second_artifact_fails(self):
        deep = self.build.row("/stacks/deep?r=1")
        frames = [frame(i, url, line) for i, (url, line) in enumerate(stacks.expected_deep())]
        frames[70]["resolution"]["line"] += 1
        self.build.stack(deep, frames, total_depth=150, recorded=150, omitted=0)
        digest = "d" * 64
        self.backend.artifact("stack", b"one stack", sha256=digest)
        self.backend.artifact("stack", b"the same stack again", sha256=digest)
        for index in range(stacks.REPEATS):
            self.build.stack(self.build.row(f"/stacks/repeat?i={index}"), [], digest=digest)
        stacks.verify(self.run_)
        self.assertEqual(self.statuses()["150-frame stack through wrappers"], "FAIL")
        self.assertEqual(self.statuses()["one call site's stack sent once"], "FAIL")

    def test_body_kept_compares_bytes_and_digest(self):
        row = self.build.row("/bodies/json?r=1")
        self.build.kept_body(row, bodies.JSON_BODY)
        problems = []
        bodies.kept(self.run_, "/bodies/json?r=1", bodies.JSON_BODY, problems)
        self.assertEqual(problems, [])
        self.build.kept_body(row, bodies.JSON_BODY[:-1])
        self.run_.rows(refresh=True)
        bodies.kept(self.run_, "/bodies/json?r=1", bodies.JSON_BODY, problems)
        self.assertEqual(len(problems), 1, problems)

    def test_web_font_load_after_its_cache_probe(self):
        # Blink first asks only the cache for a web font and loads it again on a miss.
        self.build.row("/bodies/font.woff2?r=1", failed=True, error_code=bodies.CACHE_MISS,
                       response_body={"case": "failed_before_response"})
        self.build.kept_body(self.build.row("/bodies/font.woff2?r=1"), bodies.FONT)
        problems = []
        bodies.kept(self.run_, "/bodies/font.woff2?r=1", bodies.FONT, problems, cache_probe=True)
        self.assertEqual(problems, [])
        bodies.kept(self.run_, "/bodies/font.woff2?r=1", bodies.FONT, problems)
        self.assertEqual(problems, ["/bodies/font.woff2?r=1: 2 rows"])

    def test_limits_long_target_and_password_form(self):
        target = "/limits/graphql?query=" + "f" * 8200
        self.get(target)
        row = self.build.row(target)
        self.build.request_target(row, target.encode())
        form = b"user=reb&secret=not-a-real-password"
        self.get("/limits/password", method="POST", body=form)
        password = self.build.row("/limits/password", "POST")
        # A content session reads a password form post whole, keeps it and marks it.
        self.build.request_body(password, 4, form, flags=0xD3)
        limits.verify(self.run_)
        self.assertEqual(self.statuses()["8 KB GraphQL GET URL"], "PASS", self.report.lines)
        self.assertEqual(self.statuses()["password form post"], "PASS", self.report.lines)
        self.assertEqual(self.statuses()["page step limits:json"], "FAIL")
        # An older browser's credential-form refusal, or a kept body without the
        # mark or the read flag, fails.
        for state, flags, version in ((11, 0x11, 1), (4, 0x53, 2), (4, 0x93, 2), (4, 0xD3, 1)):
            self.report.lines.clear()
            self.backend.events.clear()
            self.build.request_body(password, state, form, flags=flags, version=version)
            self.run_.records(refresh=True)
            limits.verify(self.run_)
            self.assertEqual(self.statuses()["password form post"], "FAIL", (state, flags, version))
        # The cleared events took the full target with them.
        self.assertEqual(self.statuses()["8 KB GraphQL GET URL"], "FAIL")

    def volume_evidence(self, memory=(100_000, 120_000)):
        """Rows, records and artifacts a correct capture keeps for the volume page, at small sizes."""
        connection = http.client.HTTPConnection("127.0.0.1", self.fx.port, timeout=20)

        def send(method, target, body=None):
            connection.request(method, target, body=body)
            return connection.getresponse().read()

        for index in range(volume.RESPONSES):
            target = f"/volume/response?i={index}"
            self.build.kept_body(self.build.row(target), send("GET", target))
        for index in range(volume.REQUESTS):
            data = payload(f"request-{index}", volume.REQUEST_SIZE)
            target = f"/volume/request?i={index}"
            send("POST", target, data)
            self.build.request_body(self.build.row(target, "POST"), 4, data, flags=0x53)
        source = send("GET", "/volume/script.js")
        self.backend.artifact("javascript", source)
        self.build.row("/volume/script.js", response_body={"case": "source_artifact"})
        self.fx._beacons.update({name: [{"ok": True, "value": volume.REQUESTS}] for name in volume.RESULTS})
        self.fx._beacons["volume:script"] = [{"ok": True, "value": volume.SCRIPT_BYTES * 2}]
        for index in range(volume.POSTS):
            data = f"reb-post-{index}-".encode() + b"p" * 400
            send("POST", "/volume/post", data)
            # Two bodies the artifact queue refused.
            self.build.request_body(self.build.row("/volume/post", "POST"), 8 if index in (3, 4) else 4, data,
                                    flags=0x53)
        connection.close()
        self.backend.summary = {"checks": [{"code": "request_content_not_retained", "category": "request_body",
                                            "reason": volume.TRANSFER_REFUSED, "count": "2"}]}
        rest, peak = memory
        rests = {phase: [rest] * 8 for phase in volume.PHASES}
        self.run_.measurements[volume.NAME] = volume.Memory(
            4242, rests, {"responses": [rest, peak, rest], "requests": [rest, peak], "script": [rest]})
        # The same Brave without a session grows by half as much.
        alone = rest + (peak - rest) // 2
        self.run_.measurements[volume.REFERENCE] = volume.Memory(
            4343, rests, {"responses": [rest, alone], "requests": [alone], "script": [rest]})

    def test_volume_bodies_script_posts_and_memory(self):
        sizes = {"RESPONSE_SIZE": 64 * 1024, "REQUEST_SIZE": 48 * 1024, "SCRIPT_BYTES": 4096, "POSTS": 40,
                 "RESPONSE_TOTAL_MIN": 256 * 1024, "REQUEST_TOTAL_MIN": 128 * 1024}
        with contextlib.ExitStack() as patches:
            for name, value in sizes.items():
                patches.enter_context(mock.patch.object(volume, name, value))
            self.volume_evidence()
            volume.verify(self.run_)
            cases = ["response bodies past 512 MiB", "request bodies past 256 MiB", "compiled script past 16 MiB",
                     "40 small POSTs", "no content budget or size limit", "browser memory while the bodies pass"]
            self.assertEqual(self.statuses(), {case: "PASS" for case in cases}, self.report.lines)
            self.assertIn("responses (0 MiB) +20 MiB with capture, +10 MiB without, capture's share +10 MiB",
                          self.report.lines[-1].detail)
            self.assertTrue(any(note.startswith("volume memory: ") for note in self.run_.notes), self.run_.notes)

            # A body cut at an older browser's 16 MiB, a summary naming a budget, an
            # uncounted refusal and a browser that held a whole body each fail.
            self.backend.rows[0]["response_body"]["captured_length"] = "16"
            self.backend.summary["checks"][0]["count"] = "1"
            self.backend.summary["checks"].append({"code": "request_content_not_retained", "category": "response_body",
                                                   "reason": "not_captured_session_budget", "count": "1"})
            self.run_.measurements[volume.NAME].phases["responses"].append(
                110_000 + volume.SHARE_LIMITS["responses"] // 1024)
            self.report.lines.clear()
            self.run_.rows(refresh=True)
            volume.verify(self.run_)
            failed = {"response bodies past 512 MiB", "40 small POSTs", "no content budget or size limit",
                      "browser memory while the bodies pass"}
            self.assertEqual({case for case, status in self.statuses().items() if status == "FAIL"}, failed,
                             self.report.lines)

    def test_volume_needs_the_browser_process(self):
        self.run_.measurements[volume.NAME] = None
        volume.check_memory(self.run_)
        self.assertEqual(self.report.lines[-1].status, "FAIL")
        self.assertIn("not found", self.report.lines[-1].detail)

    def test_volume_memory_samples_every_phase_at_its_end(self):
        # Phases that end before the first interval sample still have one.
        with mock.patch.object(volume, "footprint_kib", return_value=100_000), \
                mock.patch.object(volume, "BASELINE_SECONDS", 0), \
                mock.patch.object(volume, "SAMPLE_SECONDS", 3600), \
                mock.patch.object(self.run_, "wait", return_value=True), \
                mock.patch.object(self.run_.fixture, "wait_beacons"), \
                mock.patch.object(self.run_.fixture, "release") as release:
            memory = volume.measure(self.run_, volume.NAME, 4242)
        self.assertTrue(all(memory.phases.get(phase) for phase in volume.PHASES), memory.phases)
        # The page waits at each phase's gate until the driver has read it at rest.
        self.assertEqual([call.args[0] for call in release.call_args_list],
                         [f"{volume.NAME}:{phase}:go" for phase in volume.PHASES])
        for phase in volume.PHASES:
            self.assertIn(f"REB.wait('{volume.NAME}:{phase}:go'", volume.INDEX)

    def test_volume_memory_grows_from_each_phase_rest(self):
        # Memory the responses left allocated is not charged to the requests.
        memory = volume.Memory(4242, {"responses": [100_000, 101_000, 99_000], "requests": [150_000]},
                               {"responses": [100_000, 160_000], "requests": [150_000, 160_000]})
        self.assertEqual(memory.growth("responses"), 60_000 * 1024)
        self.assertEqual(memory.growth("requests"), 10_000 * 1024)
        self.assertIsNone(memory.growth("script"))

    def test_volume_reference_runs_the_session_browser_arguments(self):
        with mock.patch.object(self.run_.options, "brave", Path("/nonexistent/brave")):
            refused = volume.reference(self.run_, "/brave --user-data-dir=/profile --no-first-run")
        self.assertIn("runs without --disable-background-networking", refused)
        # The uploads are strings: a typed array the page built would be a VM snapshot, not a request body.
        self.assertNotIn("Array(", volume.INDEX)

    def test_volume_memory_needs_the_page_without_a_session(self):
        self.run_.measurements[volume.NAME] = volume.Memory(4242, {"responses": [100_000] * 8},
                                                            {"responses": [120_000]})
        self.run_.measurements[volume.REFERENCE] = "no Brave executable to run the page without a session"
        volume.check_memory(self.run_)
        self.assertEqual(self.report.lines[-1].status, "FAIL")
        self.assertIn("without a session: no Brave executable", self.report.lines[-1].detail)

    def test_reserve_refusals_are_named_and_counted(self):
        with tempfile.TemporaryDirectory() as directory:
            self.run_.session.document["session_dir"] = directory
            stats = os.statvfs(directory)
            above = stats.f_bavail * stats.f_frsize + 2**40
            log = Path(directory) / "artifact-receiver.log"
            log.write_text(f"Artifact store ready\nArtifact store: disk reserve {above} bytes; an artifact ...\n")
            response = self.build.row("/reserve/response", response_body={"case": reserve.REFUSED})
            request_row = self.build.row("/reserve/request", "POST")
            self.build.request_body(request_row, 13, b"x" * 1000, flags=0x51)
            self.fx._beacons.update({name: [{"ok": True, "value": 1}] for name in reserve.RESULTS})
            self.backend.summary = {"checks": [{"code": "request_content_not_retained", "category": category,
                                                "reason": reserve.REFUSED, "count": "1"}
                                               for category in ("request_body", "response_body")]}
            reserve.verify(self.run_)
            cases = {"receiver disk reserve": "PASS", "bodies refused for the disk reserve": "PASS"}
            self.assertEqual(self.statuses(), cases, self.report.lines)

            # A stored body, a reserve below the free space or an uncounted refusal fails.
            response["response_body"] = {"case": "captured", "artifact_id": "9"}
            self.backend.artifact("response_body", b"kept")
            log.write_text("Artifact store: disk reserve 1 bytes; an artifact ...\n")
            self.backend.summary["checks"].pop()
            self.report.lines.clear()
            self.run_.rows(refresh=True)
            reserve.verify(self.run_)
            self.assertEqual(self.statuses(), {case: "FAIL" for case in cases}, self.report.lines)
            detail = self.report.lines[-1].detail
            for problem in ("response case captured", "1 request or response bodies were stored",
                            "counts no response_body"):
                self.assertIn(problem, detail)

    def test_reserve_environment_is_above_the_free_space(self):
        with tempfile.TemporaryDirectory() as directory:
            stats = os.statvfs(directory)
            free = stats.f_bavail * stats.f_frsize // 2**20
            reserved = int(reserve.environment(Path(directory))["REB_ARTIFACT_DISK_RESERVE_MIB"])
            self.assertGreaterEqual(reserved, free + reserve.ABOVE_FREE_MIB - 64)
            self.assertLessEqual(len(str(reserved)), 10, "the launcher takes at most ten digits")

    def test_tabs_unresolved_fails_and_nothing_passes_without_rows(self):
        self.backend.summary = {"checks": [], "request_tabs": {"unresolved": "2", "unresolved_reasons": {"worker": "2"}}}
        tabs.verify(self.run_)
        self.assertEqual(self.statuses()["zero unresolved"], "FAIL")
        self.report.lines.clear()
        self.backend.summary = {"checks": [], "request_tabs": {"unresolved": "0", "rows": "12"}}
        tabs.verify(self.run_)
        self.assertEqual(self.statuses()["zero unresolved"], "PASS")
        self.assertNotIn("PASS", {line.status for line in self.report.lines if line.case != "zero unresolved"})
        self.assertEqual(self.statuses()["window.open first document and a closed last tab"], "MANUAL")
        self.assertEqual(self.statuses()["speculation-rules prefetch and prerender"], "MANUAL")

    def test_metadata_session_finds_a_leaked_value(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "brave-profile").mkdir()
            (root / "brave-profile" / "Cookies").write_bytes(b"reb-secret-js-cookie")
            (root / "events.jsonl").write_text("{}\n")
            self.run_.session.document["session_dir"] = directory
            # A metadata row keeps only its host, without the port, in domain and path.
            host_only = {"host": None, "target_kind": "host"}
            post = self.build.row(None, "POST", domain="127.0.0.1", path="127.0.0.1", **host_only)
            self.build.request_body(post, 3, b"reb-secret-body-value", flags=0)
            row = self.build.row(None, domain="localhost", path="localhost", **host_only)
            self.build.stack(row, [{"index": 0, "kind": "javascript", "eval": True,
                                    "resolution": {"status": "unresolved", "reason": "source_not_retained"}}])
            metadata.verify(self.run_)
            self.assertEqual(self.statuses(), {"no header, cookie or body value recorded": "PASS",
                                               "eval frame in a metadata session": "PASS"}, self.report.lines)
            self.report.lines.clear()
            (root / "artifacts").mkdir()
            (root / "artifacts" / "1.bin").write_bytes(b"x reb-secret-body-value x")
            metadata.verify(self.run_)
            self.assertEqual(self.statuses()["no header, cookie or body value recorded"], "FAIL")

    def test_no_stacks_session(self):
        for target in nostacks.TARGETS:
            self.build.row(target)
        nostacks.verify(self.run_)
        self.assertEqual(self.statuses(), {"no stack walk with --request-stacks=false": "PASS"}, self.report.lines)
        self.report.lines.clear()
        self.backend.events.append({"type": "request_initiator_stack", "process_id": 7, "request_id": "101"})
        nostacks.verify(self.run_)
        self.assertEqual(self.statuses()["no stack walk with --request-stacks=false"], "FAIL")

    def test_session_context_matches_each_kind(self):
        with tempfile.NamedTemporaryFile("w", suffix=".log") as log:
            log.write("Native switches: request_stacks=1 promise_stacks=1\n")
            log.flush()
            self.run_.session.document["log_file"] = log.name
            self.backend.context = {"capture_options": {"request_content": True, "canvas_images": True,
                                                        "request_stacks": True, "document_start": "permitted",
                                                        "shields_lists": {"state": "off"}}}
            driver.check_context(self.run_)
            self.assertEqual(self.report.lines[-1].status, "PASS")
            # Filter lists would block some fixtures, so a result must not depend on them.
            for lists in ({"state": "loaded"}, {"state": "unknown"}, None):
                self.backend.context["capture_options"]["shields_lists"] = lists
                driver.check_context(self.run_)
                self.assertIn("capture_options.shields_lists.state", self.report.lines[-1].detail)
            self.backend.context["capture_options"]["shields_lists"] = {"state": "off"}
            self.run_.kind = "metadata"
            driver.check_context(self.run_)
            self.assertEqual(self.report.lines[-1].status, "FAIL")
            for kind in ("volume", "reserve"):
                self.run_.kind = kind
                driver.check_context(self.run_)
                self.assertEqual(self.report.lines[-1].status, "PASS", kind)
            # A backend that still reports content limits is stale.
            self.backend.context["capture_options"]["content_limits"] = {"request_content_budget_mib": 256}
            driver.check_context(self.run_)
            self.assertIn("capture_options.content_limits", self.report.lines[-1].detail)

    def test_debugger_observations(self):
        page = debugger.index_page(self.fx.cross_site_origin)
        debugger.STATE = debugger.State()
        debugger.STATE.observed = {
            "request_watch_match": {"debugger_observation": {"status": "decoded"}},
            "listener_dispatch": {"debugger_observation": {"detail": {"event_type": "click"}, "site": {
                "resolution": {"status": "resolved", "line": line_of(page, "function onWatchedClick")}}}},
            "csp_violation": {"debugger_observation": {"detail": {"directive": "img-src", "blocked_host": "localhost"}}},
        }
        debugger.STATE.stack = {"frames": [frame(0, "/debugger/index.html", line_of(page, "fetch('/api/x"))]}
        self.keep(debugger.STATE)
        debugger.verify(self.run_)
        self.assertEqual(set(self.statuses().values()), {"PASS"}, self.report.lines)
        self.assertEqual(len(self.report.lines), 6)
        self.report.lines.clear()
        debugger.STATE = debugger.State()
        debugger.STATE.error = "get_native_console never listed the page"
        debugger.verify(self.run_)
        self.assertEqual(self.statuses(), {"arm a watch": "FAIL"})

    def keep(self, state):
        """Kept-rule evidence that matches the kept page."""
        state.kept_reply = {"origin": self.fx.origin, "frame": "top"}
        state.kept_state = {"session_id": "5", "target_id": "22", "origin": self.fx.origin, "frame": "top",
                            "rules": {"requests": [{"url_contains": "/api/kept"}], "events": ["click"]}}
        state.kept_records = [
            ("request_watch_match", frame(0, "/debugger/kept.html?n=1",
                                          line_of(debugger.KEPT_PAGE, "fetch('/api/kept"))["resolution"]),
            ("listener_dispatch", frame(0, "/debugger/kept.html?n=1",
                                        line_of(debugger.KEPT_PAGE, "function onKeptClick"))["resolution"])]
        state.cleared_state = None
        state.after_clear = []

    def test_debugger_kept_rules_fail_on_each_difference(self):
        page = debugger.index_page(self.fx.cross_site_origin)
        cases = {
            "keep the rules for later documents of the origin": [
                lambda s: setattr(s, "kept_reply", None),
                lambda s: setattr(s, "kept_reply", {"origin": self.fx.origin, "frame": "child"}),
                lambda s: s.kept_state["rules"].update(dom=[{"element": 1}]),
                lambda s: setattr(s, "kept_error", "watch with keep was not armed")],
            "kept rules arm a new tab's document before its own scripts": [
                lambda s: s.kept_records.pop(0),
                lambda s: s.kept_records.append(("request_watch_match", frame(
                    0, "/debugger/kept-child.html", line_of(debugger.KEPT_CHILD, "fetch('/api/kept"))["resolution"])),
                lambda s: s.kept_records.append(("listener_dispatch", {"status": "unresolved",
                                                                       "reason": "source_artifact_missing"})),
                lambda s: s.kept_records.append(s.kept_records[0][:1] + ({**s.kept_records[0][1], "line": 1},))],
            "unwatch forgets the kept rules": [
                lambda s: setattr(s, "cleared_state", {"origin": self.fx.origin, "frame": "top"}),
                lambda s: setattr(s, "cleared_state", "not read"),
                lambda s: s.after_clear.append({"type": "listener_dispatch"})],
        }
        for case, changes in cases.items():
            for change in changes:
                self.report.lines.clear()
                debugger.STATE = debugger.State()
                debugger.STATE.observed = {
                    "request_watch_match": {"debugger_observation": {"status": "decoded"}},
                    "listener_dispatch": {"debugger_observation": {"detail": {"event_type": "click"}, "site": {
                        "resolution": {"status": "resolved", "line": line_of(page, "function onWatchedClick")}}}},
                    "csp_violation": {"debugger_observation": {"detail": {"directive": "img-src",
                                                                          "blocked_host": "localhost"}}},
                }
                debugger.STATE.stack = {"frames": [frame(0, "/debugger/index.html", line_of(page, "fetch('/api/x"))]}
                self.keep(debugger.STATE)
                change(debugger.STATE)
                debugger.verify(self.run_)
                failed = {name for name, status in self.statuses().items() if status != "PASS"}
                self.assertEqual(failed, {case}, self.report.lines)

    def test_kept_pages_trigger_their_rules_from_the_first_script(self):
        for name, text in (("/debugger/kept.html", debugger.KEPT_PAGE),
                           ("/debugger/kept-child.html", debugger.KEPT_CHILD)):
            status, _, body = self.get(name)
            self.assertEqual((status, body.decode()), (200, text))
            first = text.index("<script>\n")
            self.assertLess(first, text.index(".click();"))
            self.assertLess(first, text.index("fetch('/api/kept"))
        self.assertIn('<iframe src="/debugger/kept-child.html">', debugger.KEPT_PAGE)

    def test_debugger_settle_waits_only_for_a_pending_source(self):
        waiting = {"frames": [{"resolution": {"status": "unresolved", "reason": "source_artifact_missing"}}]}
        resolved = {"frames": [{"resolution": {"status": "resolved", "line": 14}}]}
        reads = iter([waiting, waiting, resolved])
        self.assertIs(debugger.settle(lambda: next(reads), debugger.top_frame, 5, 0), resolved)
        never = {"frames": [{"resolution": {"status": "unresolved", "reason": "source_not_retained"}}]}
        calls = []
        self.assertIs(debugger.settle(lambda: calls.append(1) or never, debugger.top_frame, 5, 0), never)
        self.assertEqual(len(calls), 1)
        self.assertIs(debugger.settle(lambda: waiting, debugger.top_frame, 0, 0), waiting)
        site = {"debugger_observation": {"site": {"resolution": {"status": "resolved", "line": 7}}}}
        self.assertEqual(debugger.listener_site(site), {"status": "resolved", "line": 7})

    # What session_context.rs reports for a paced session.
    WASM_SAMPLING = {"version": 1, "streams": ["br_table", "call_indirect"], "window_ms": 1000, "every_record": False,
                     "records_per_window": 1024, "samples_per_function": None, "samples_per_indirect_site": None,
                     "function_allow_count": 0, "function_deny_count": 0, "module_allowlist": False,
                     "reset": "available"}

    def wasm_evidence(self, records=3000, indirect=200, seconds=3.4, function=None, gap=True, generation=3):
        """A paced capture of the hot loop: records spread over the loop, every function, one ordinal."""
        module = self.backend.artifact("wasm_module", wasm.MODULE)
        other = self.backend.artifact("wasm_module", b"another module")
        self.get("/__beacon?m=wasm:hot", method="POST", body=json.dumps({"ok": True, "value": 900000}).encode())
        self.backend.context = {"capture_options": {"wasm_sampling": dict(self.WASM_SAMPLING)}}

        def observation(kind, artifact, index, count, function_index):
            time = 10**9 + index * int(seconds * wasm.SECOND_NS) // max(count, 1)
            return {"type": kind, "artifact_id": artifact, "process_id": 7, "monotonic_time_ns": str(time),
                    "wasm_observation": {"status": "decoded", "function_index": function_index, "sample_index": index}}
        events = [observation("wasm_dispatch_observation", module, index, records,
                              index % wasm.FUNCTIONS if function is None else function) for index in range(records)]
        events += [observation("wasm_indirect_observation", module, index, indirect, wasm.RUN_INDEX)
                   for index in range(indirect)]
        # Another page's module never counts toward this loop.
        events.append(observation("wasm_dispatch_observation", other, 0, 1, 0))
        events.append({"type": "wasm_dispatch_overflow", "artifact_id": "0", "process_id": 7})
        self.backend.events = events
        if gap:
            self.backend.summary["checks"] = [{"code": "named_gap", "category": "vm", "count": "9",
                                               "reason": "native_wasm_dispatch_budget_incomplete"}]
        wasm.STATE = wasm.State()
        wasm.STATE.reset = {"ok": True, "action": "reset_wasm_sample_budgets", "generation": generation}

    def test_wasm_pacing_passes_on_a_paced_capture(self):
        self.wasm_evidence()
        wasm.verify(self.run_)
        self.assertEqual(self.statuses(), {"session context wasm_sampling": "PASS", "br_table paced per window": "PASS",
                                           "call_indirect paced per window": "PASS",
                                           "paced remainder is named": "PASS",
                                           "reset_wasm_sample_budgets mid-loop": "PASS"}, self.report.lines)

    def test_wasm_pacing_fails_on_each_difference(self):
        cases = [
            ("a 16-record cap", {"records": 16, "indirect": 16},
             {"br_table paced per window", "call_indirect paced per window"}),
            ("a session-wide stop after one second", {"seconds": 0.9},
             {"br_table paced per window", "call_indirect paced per window"}),
            ("one function past its allowance", {"function": 3, "seconds": 2.5}, {"br_table paced per window"}),
            ("a silent remainder", {"gap": False}, {"paced remainder is named"}),
            ("a refused reset", {"generation": 0}, {"reset_wasm_sample_budgets mid-loop"}),
        ]
        for name, changes, failing in cases:
            with self.subTest(name):
                self.setUp()
                self.wasm_evidence(**changes)
                wasm.verify(self.run_)
                self.assertEqual({case for case, status in self.statuses().items() if status == "FAIL"}, failing,
                                 self.report.lines)
        self.setUp()
        self.wasm_evidence()
        self.backend.context["capture_options"]["wasm_sampling"]["records_per_window"] = 16
        wasm.verify(self.run_)
        self.assertEqual(self.statuses()["session context wasm_sampling"], "FAIL")

    def test_report_never_passes_a_manual_or_skipped_case(self):
        report = Report("x")
        report.manual("#1", "a", "steps")
        report.skipped("#1", "b", "why")
        self.assertEqual((report.exit_code, report.count("PASS")), (0, 0))
        self.assertFalse(report.check("#1", "c", ["broken"], "fine"))
        self.assertEqual(report.exit_code, 1)
        with self.assertRaises(ValueError):
            report.add("OK", "#1", "d", "not a status")
