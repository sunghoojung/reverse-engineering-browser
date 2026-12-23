#!/usr/bin/env python3
"""Offline checks of the live acceptance fixtures and drivers; no browser runs.

The fixture routes are requested over loopback and must answer what each case
expects. Page scripts are syntax-checked, and the stack cases' expected frames
are compared with the frames V8 itself records, when Node.js is installed. The
evidence readers and case checks run against a stand-in backend that answers
with the JSON shapes of apps/origin-trace-backend, built from fixture receipts,
so each check is seen to pass on matching evidence and fail on a difference.
"""

from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys
import unittest

# unittest.main() runs the TestCase classes found in this module.
from live_acceptance_tests.evidence import Evidence  # noqa: F401
from live_acceptance_tests.callers import Callers  # noqa: F401
from live_acceptance_tests.console_waits import ConsoleWaits  # noqa: F401
from live_acceptance_tests.exchanges import Exchanges  # noqa: F401
from live_acceptance_tests.fixture_routes import FixtureRoutes  # noqa: F401
from live_acceptance_tests.kinds import TablesKind, WasmEveryRecordStore  # noqa: F401
from live_acceptance_tests.own_sessions import SamplingAccounts, StreamEnds, WorkerSites  # noqa: F401
from live_acceptance_tests.page_scripts import PageScripts  # noqa: F401
from live_acceptance_tests.pausing import PausingCases  # noqa: F401
from live_acceptance_tests.shared_thread import SharedThread  # noqa: F401
from live_acceptance_tests.sockets import SocketServer, StoredSockets  # noqa: F401
from live_acceptance_tests.withheld import Withheld  # noqa: F401


TOOLS = Path(__file__).resolve().parent


class Unavailable(unittest.TestCase):
    """Without a browser the entry point says UNAVAILABLE and exits 2, never PASS."""

    def run_entry(self, *arguments):
        environment = {key: value for key, value in os.environ.items() if key != "REB_BRAVE_BINARY"}
        return subprocess.run([sys.executable, str(TOOLS / "check-live-acceptance.py"), *arguments],
                              capture_output=True, text=True, env=environment, timeout=60, check=False)

    def test_no_browser(self):
        result = self.run_entry("--session", "content")
        self.assertEqual(result.returncode, 2)
        self.assertTrue(result.stderr.startswith("UNAVAILABLE: set REB_BRAVE_BINARY"), result.stderr)
        self.assertEqual(result.stdout, "")

    def test_a_missing_browser(self):
        result = self.run_entry("--brave", "/nonexistent/Brave Browser Development", "--session", "metadata")
        self.assertEqual(result.returncode, 2)
        self.assertIn("UNAVAILABLE: no Brave executable", result.stderr)

    def test_a_missing_reb_api(self):
        result = self.run_entry("--brave", sys.executable, "--reb-api", "/nonexistent/reb-api")
        self.assertEqual(result.returncode, 2)
        self.assertIn("UNAVAILABLE: no reb-api", result.stderr)

    def test_an_unknown_area_is_refused(self):
        result = self.run_entry("--only", "nonsense")
        self.assertEqual(result.returncode, 2)
        self.assertIn("unknown areas: nonsense", result.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=1)
