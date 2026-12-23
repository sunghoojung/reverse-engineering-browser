#!/usr/bin/env python3
"""Bounded Git fixtures for integrated-build preservation guards; no browser download."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from integrated_brave_state_tests.bootstrap import BootstrapTests
from integrated_brave_state_tests.carry import CarryTests
from integrated_brave_state_tests.carry_parts import CarryParts  # noqa: F401 (unittest finds it here)
from integrated_brave_state_tests.checkout import CheckoutTests
from integrated_brave_state_tests.fixture import StateFixture
from integrated_brave_state_tests.handoff import HandoffTests
from integrated_brave_state_tests.patch_advance import PatchAdvanceTests
from integrated_brave_state_tests.sync import SyncTests


class StateGuards(PatchAdvanceTests, CheckoutTests, BootstrapTests, HandoffTests, SyncTests,
                  CarryTests, StateFixture, unittest.TestCase):
    """Each preservation guard against owned fixture checkouts, grouped by command."""


class GitFixtureIsolation(unittest.TestCase):
    def test_hook_environment_cannot_modify_a_sentinel_repository(self):
        clean = {key: value for key, value in os.environ.items()
                 if not key.startswith("GIT_")}
        with tempfile.TemporaryDirectory() as directory:
            sentinel = Path(directory) / "sentinel"
            subprocess.run(["git", "init", "-q", str(sentinel)], env=clean, check=True)
            sentinel_git = sentinel / ".git"

            def snapshot():
                return {str(path.relative_to(sentinel)): path.read_bytes()
                        for path in sentinel.rglob("*") if path.is_file()}

            before = snapshot()
            poisoned = dict(clean, GIT_DIR=str(sentinel_git), GIT_WORK_TREE=str(sentinel),
                            GIT_INDEX_FILE=str(sentinel_git / "sentinel-index"),
                            GIT_COMMON_DIR=str(sentinel_git), GIT_CONFIG_COUNT="1",
                            GIT_CONFIG_KEY_0="core.worktree", GIT_CONFIG_VALUE_0=str(sentinel))
            result = subprocess.run([
                sys.executable, __file__,
                "StateGuards.test_patch_advance_reuses_one_file_and_preserves_receipt_and_indexes",
            ], env=poisoned, capture_output=True, text=True, timeout=120)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(snapshot(), before, "Git fixture modified its caller's repository")


if __name__ == "__main__":
    unittest.main()
