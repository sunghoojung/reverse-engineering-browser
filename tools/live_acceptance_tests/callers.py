"""The callers area judges who each row says asked for its load."""

from __future__ import annotations

from live_acceptance import callers
from live_acceptance.pages import line_of
from live_acceptance_tests.evidence_case import EvidenceCase


class Callers(EvidenceCase):
    def capture(self):
        """What a correct capture answers for every load of the page."""
        for path, marker in callers.ASKED.items():
            row = self.build.row(f"{path}?r=1")
            frame = {"index": 0, "resolution": {"status": "resolved", "url": f"http://127.0.0.1:1{callers.SCRIPT}",
                                                "line": line_of(callers.ASK, marker)}}
            if path == "/callers/fetch":
                self.build.stack(row, [frame], asked_earlier=False, task_segments=[])
            else:
                self.build.stack(row, [], asked_earlier=True, task_segments=[{"kind": "event", "frames": [frame]}])
        for path, initiator in callers.UNSCRIPTED.items():
            self.build.row(f"{path}?r=1", initiator=initiator)

    def test_passes_when_every_load_names_what_asked(self):
        self.capture()
        callers.verify(self.run_)
        self.assertEqual(self.statuses(), {"who asked for each load": "PASS"}, self.report.lines)

    def test_fails_on_a_load_that_reads_parser(self):
        self.capture()
        row = self.backend.rows[0]
        row["initiator"] = "parser"
        self.build.stack(row, [], state="no_script", asked_earlier=False, task_segments=[])
        self.backend.rows[-1]["initiator"] = "not_known"
        callers.verify(self.run_)
        self.assertEqual(self.statuses(), {"who asked for each load": "FAIL"})
        detail = self.report.lines[-1].detail
        self.assertIn("/callers/image.png: initiator parser", detail)
        self.assertIn("/callers/imported.js: initiators ['not_known']", detail)
