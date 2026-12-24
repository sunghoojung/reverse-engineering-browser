"""The exchanges area judges rows against what the server saw."""

from __future__ import annotations

import json

from live_acceptance import exchanges
from live_acceptance_tests.evidence_case import EvidenceCase


class Exchanges(EvidenceCase):
    def beacon(self, name, value):
        self.get(f"/__beacon?m={name}", method="POST", body=json.dumps({"ok": True, "value": value}))

    def preflights(self):
        """What the server sees of the page, and the rows a correct capture would hold."""
        asked = {"Origin": self.fx.origin, "Access-Control-Request-Method": "PUT",
                 "Access-Control-Request-Headers": "x-reb-ask"}
        for path, status, error in exchanges.PREFLIGHTS:
            self.get(f"{path}?r=1", method="OPTIONS", headers=asked)
            receipt = self.fx.receipts(path)[-1]
            self.assertEqual(receipt.status, status)
            asking = self.build.row(f"{path}?r=1", "PUT", preflights=[])
            row = self.build.row(f"{path}?r=1", "OPTIONS", initiator="preflight",
                                 status=status, failed=error is not None, error_code=error or 0,
                                 unfollowed_redirect={"path": None, "url_truncated": False} if error else None,
                                 preflight_for={"id": asking["id"]})
            asking["preflights"].append({"id": row["id"]})
            self.backend.answers[("/api/request-headers", row["root"]["request_id"])] = {"hops": [{
                "hop": 0, "network_block_missing": None,
                "request": [self.build.block("network", receipt.request.headers)],
                "response": [self.build.block("network", receipt.response_headers, receipt.status)]}]}
        self.beacon("exchanges:preflights", ["answered", "answered", "refused", "refused", "answered"])
        self.backend.summary["exclusions"] = [{"class": "cors_preflight", "unit": "requests", "count": "1"}]

    def test_preflights_pass_when_every_one_has_its_row(self):
        self.preflights()
        exchanges.verify_preflights(self.run_)
        self.assertEqual(self.statuses(), {"CORS preflights": "PASS"}, self.report.lines)

    def test_preflights_fail_without_a_row_or_a_count(self):
        self.preflights()
        self.backend.rows = [row for row in self.backend.rows if row["method"] != "OPTIONS"]
        self.backend.summary["exclusions"] = []
        exchanges.verify_preflights(self.run_)
        self.assertEqual(self.statuses(), {"CORS preflights": "FAIL"})
        self.assertIn("0 rows, the server saw 1 preflights", self.report.lines[-1].detail)
        self.assertIn("None counted, expected 1", self.report.lines[-1].detail)

    def test_preflights_fail_when_a_refused_redirect_reads_as_an_answer(self):
        self.preflights()
        redirected = next(row for row in self.backend.rows if row["method"] == "OPTIONS" and row["status"] == 302)
        redirected.update(failed=False, error_code=0, unfollowed_redirect=None)
        exchanges.verify_preflights(self.run_)
        self.assertEqual(self.statuses(), {"CORS preflights": "FAIL"})
        self.assertIn("expected -303 and a redirect that was not followed", self.report.lines[-1].detail)

    def lost_headers(self):
        self.preflights()
        for row in self.backend.rows:
            row["headers_lost"] = []
        self.backend.answers[("/api/cookie-provenance", "any")] = {"list_coverage": {
            "complete": False, "requests_without_lists": 1}}
        return self.build.row(f"{exchanges.SHARED}?r=1", headers_lost=[
            {"part": part, "reason": "no_record"} for part in ("request_headers", "sent_cookies", "received_cookies")])

    def test_lost_headers_pass_when_the_row_names_them(self):
        self.lost_headers()
        exchanges.verify_lost_headers(self.run_)
        self.assertEqual(self.statuses(), {"headers that were lost": "PASS"}, self.report.lines)

    def test_lost_headers_fail_in_silence_or_on_a_whole_row(self):
        self.lost_headers()["headers_lost"] = []
        self.backend.rows[0]["headers_lost"] = [{"part": "response_headers", "reason": "no_record"}]
        self.backend.answers[("/api/cookie-provenance", "any")] = {"list_coverage": {
            "complete": True, "requests_without_lists": 0}}
        exchanges.verify_lost_headers(self.run_)
        self.assertEqual(self.statuses(), {"headers that were lost": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("1 rows that lost {}", detail)
        self.assertIn("PUT /exchanges/cors/allowed lost", detail)
        self.assertIn("a cookie's provenance says", detail)

    def worker_answers(self):
        bodies = {**exchanges.MADE, "/exchanges/worker/passed": exchanges.PASSED}
        for path, body in bodies.items():
            row = self.build.row(f"{path}?r=1", from_service_worker=True, status=exchanges.MADE_STATUS)
            self.build.kept_body(row, body)
            # The answer's records are under an ID of their own.
            row["members"].append({"session_id": "1", "process_id": 7, "request_id": f"{row['root']['request_id']}9",
                                   "records": 3})
            self.backend.answers[("/api/request-headers", f"{row['root']['request_id']}9")] = {"hops": [{
                "hop": 0, "request": [], "response": [self.build.block("browser", [("X-Made-By", "worker")], 203)]}]}
        self.build.row("/exchanges/worker/passed?r=1", from_service_worker=False)
        script = self.build.row("/exchanges/worker/made.js?r=1", from_service_worker=True)
        script["response_body"] = {"case": "source_artifact", "response_started": {"sequence_number": "77"}}
        self.backend.artifact("javascript", exchanges.MADE_SCRIPT, creator_event_id="77")
        self.backend.artifact("javascript", b"another script", creator_event_id="78")
        self.beacon("exchanges:worker", {"text": "text a worker made\n", "blob": "a blob a worker made\n",
                                         "stream": "first second third", "passed": exchanges.PASSED.decode(),
                                         "script": "ran"})

    def test_worker_answers_pass_when_every_one_is_kept(self):
        self.worker_answers()
        exchanges.verify_worker_answers(self.run_)
        self.assertEqual(self.statuses(), {"service worker answers": "PASS"}, self.report.lines)

    def test_worker_answers_fail_without_a_body_or_a_script(self):
        self.worker_answers()
        self.backend.rows[0]["response_body"] = {"case": "service_worker"}
        self.backend.rows[-1]["response_body"] = {"case": "service_worker"}
        self.backend.answers[("/api/request-headers", "1029")] = {"hops": []}
        exchanges.verify_worker_answers(self.run_)
        self.assertEqual(self.statuses(), {"service worker answers": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("/exchanges/worker/text: the body is service_worker", detail)
        self.assertIn("/exchanges/worker/blob: the headers the worker set are not kept", detail)
        self.assertIn("0 source artifacts", detail)
