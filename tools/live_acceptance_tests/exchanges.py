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
        for path, status, answered in exchanges.PREFLIGHTS:
            self.get(f"{path}?r=1", method="OPTIONS", headers=asked)
            receipt = self.fx.receipts(path)[-1]
            self.assertEqual(receipt.status, status)
            asking = self.build.row(f"{path}?r=1", "PUT", preflights=[])
            row = self.build.row(f"{path}?r=1", "OPTIONS", initiator="preflight",
                                 status=status if answered else "failed", preflight_for={"id": asking["id"]})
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
