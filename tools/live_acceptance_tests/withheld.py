"""The withheld area judges answers that no server or not the page got."""

from __future__ import annotations

import json

from live_acceptance import withheld
from live_acceptance_tests.evidence_case import EvidenceCase

COMPLETENESS = ("/api/session/completeness", "")


class Withheld(EvidenceCase):
    def beacon(self, name, value):
        self.get(f"/__beacon?m={name}", method="POST", body=json.dumps({"ok": True, "value": value}))

    def data_urls(self):
        self.beacon("withheld:data", [20, 380])
        self.build.row(withheld.IMAGE_URL.removeprefix("data:"), response_body={"case": "renderer_answered"})
        row = self.build.row(withheld.FRAME_URL.removeprefix("data:"))
        self.build.kept_body(row, withheld.FRAME.encode())
        self.backend.answers[COMPLETENESS] = {"causes": [
            {"code": "long_data_urls", "certainty": "exclusion", "count": "2"},
            {"code": "script_data_urls", "certainty": "unproven", "count": "1"}]}
        return row

    def test_data_urls_pass_when_the_document_is_kept(self):
        self.data_urls()
        withheld.verify_data_urls(self.run_)
        self.assertEqual(self.statuses(), {"data: URLs": "PASS"}, self.report.lines)

    def test_data_urls_fail_as_a_loss_or_without_the_document(self):
        self.data_urls()["response_body"] = {"case": "not_captured_transfer_refused"}
        self.backend.answers[COMPLETENESS] = {"causes": [
            {"code": "request_content_not_retained", "certainty": "loss", "count": "2",
             "category": "request_target", "reason": "not_retained_url"}]}
        withheld.verify_data_urls(self.run_)
        self.assertEqual(self.statuses(), {"data: URLs": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("body not_captured_transfer_refused, expected its HTML", detail)
        self.assertIn("counts content as lost", detail)
        self.assertIn("says [] of the URL the script made", detail)

    def blocked_bodies(self):
        rows = {}
        for name, (status, length) in withheld.BLOCKED.items():
            self.get(f"/withheld/orb/{name}?r=1")
            rows[name] = self.build.row(f"/withheld/orb/{name}?r=1", status=status, response_body={
                "case": "blocked_by_orb", "body_length": str(length)})
        self.get(f"{withheld.BLOCKED_IMAGE}?r=1")
        rows["image"] = self.build.row(f"{withheld.BLOCKED_IMAGE}?r=1", status="failed", response_body={
            "case": "blocked_by_orb", "body_length": None})
        for name, row in rows.items():
            receipt = self.fx.receipts(f"/withheld/orb/{name}")[0]
            row.update(transfer_size=None, resource_size=None)
            self.backend.answers[("/api/request-headers", row["root"]["request_id"])] = {"hops": [{
                "response": [self.build.block("network", receipt.response_headers, receipt.status)]}]}
        self.build.row(f"{withheld.BODYLESS}?r=1", "HEAD", response_body={"case": "empty", "body_length": "0"})
        self.beacon("withheld:orb", [["opaque", 0]] * 4 + ["failed"])
        return rows

    def test_blocked_bodies_pass_when_each_says_so(self):
        self.blocked_bodies()
        withheld.verify_blocked_bodies(self.run_)
        self.assertEqual(self.statuses(), {"bodies ORB blocked": "PASS"}, self.report.lines)

    def refused(self):
        rows = {}
        for path, (reason, error, initiator) in withheld.REFUSED.items():
            row = rows[path] = self.build.row(f"{path}?r=1", status="failed", blocked_reason=reason, error_code=error,
                                              initiator=initiator or "unknown", headers_lost=[])
            self.backend.answers[("/api/request-stack", row["root"]["request_id"])] = {"status": "recorded"}
        self.beacon("withheld:refused", ["refused"] * withheld.REFUSALS)
        return rows

    def test_requests_never_sent_pass_with_a_row_and_a_reason(self):
        self.refused()
        withheld.verify_refused_requests(self.run_)
        self.assertEqual(self.statuses(), {"requests never sent": "PASS"}, self.report.lines)

    def test_requests_never_sent_fail_without_a_reason_or_when_sent(self):
        rows = self.refused()
        rows["/withheld/refused/fetch"]["blocked_reason"] = None
        self.backend.answers[("/api/request-stack", rows["/withheld/refused/beacon"]["root"]["request_id"])] = {
            "status": "not_recorded"}
        self.get("/withheld/refused/script?r=1")
        withheld.verify_refused_requests(self.run_)
        self.assertEqual(self.statuses(), {"requests never sent": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("/withheld/refused/fetch: ('failed', None, -30, 'script', [])", detail)
        self.assertIn("/withheld/refused/beacon: the script that asked is not named", detail)
        self.assertIn("/withheld/refused/script: 1 rows, the server saw 1, expected one row and nothing sent", detail)

    def test_a_blocked_body_that_reads_as_empty_fails(self):
        rows = self.blocked_bodies()
        rows["sized"].update(response_body={"case": "empty", "body_length": "0"}, transfer_size="0")
        self.backend.answers[("/api/request-headers", rows["image"]["root"]["request_id"])] = {"hops": []}
        withheld.verify_blocked_bodies(self.run_)
        self.assertEqual(self.statuses(), {"bodies ORB blocked": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("/withheld/orb/sized: status 200, body empty of 0", detail)
        self.assertIn("/withheld/orb/sized: sizes 0 and None, expected none", detail)
        self.assertIn("/withheld/orb/image: the headers the server sent are not kept", detail)
