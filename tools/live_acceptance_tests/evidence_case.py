"""One area's checks against a stand-in backend and the fixture's own receipts."""

from __future__ import annotations

import contextlib
import io
import unittest

from live_acceptance.evidence import Session
from live_acceptance.report import Report
from live_acceptance.run import Run
from live_acceptance_tests.fake_backend import Builder, FakeBackend
from live_acceptance_tests.support import INSTANCE, OPTIONS, fixture_for_all, request


class EvidenceCase(unittest.TestCase):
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
