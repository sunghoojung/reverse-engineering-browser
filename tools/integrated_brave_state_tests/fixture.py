"""The fixture checkouts every StateGuards test starts from."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch


HELPER = Path(__file__).resolve().parent.with_name("check-integrated-brave-state.py")
# The state helper and what it imports, for tests that stage them in a fixture repository.
HELPER_FILES = (HELPER.name, "brave_carry.py", "brave_patch_advance.py", "brave_patch_contract.py")


def git(path, *arguments):
    return subprocess.check_output(["git", "-C", str(path), *arguments],
                                   stderr=subprocess.DEVNULL).decode().strip()


class StateFixture:
    """Owned repository, Brave, Chromium and V8 checkouts, and the helper under test."""

    def setUp(self):
        # Git hooks export routing/config variables. Every child, including the
        # scripts under test, must address the fixture and never the caller's
        # repository. Restore the caller's environment after each test.
        environment = {key: value for key, value in os.environ.items()
                       if not key.startswith("GIT_")}
        # TestCase.enterContext needs Python 3.11; the documented floor is 3.8.
        environment_patch = patch.dict(os.environ, environment, clear=True)
        environment_patch.start()
        self.addCleanup(environment_patch.stop)
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.repo = self.root / "repository"
        self.brave = self.root / "upstream/src/brave"
        self.chromium = self.brave.parent
        self.v8 = self.chromium / "v8"
        self.receipt = self.root / "receipt.json"
        for path in (self.repo, self.chromium, self.brave, self.v8):
            path.mkdir(parents=True, exist_ok=True)
            git(path, "init", "-q")
            git(path, "config", "user.name", "Fixture")
            git(path, "config", "user.email", "fixture@example.invalid")
            ignored = "/build/\n/out/\n__pycache__/\n" if path == self.repo else "brave/\nv8/\nignored/\nbuild/\nout/\n"
            (path / ".gitignore").write_text(ignored)
            (path / "tracked.txt").write_text("original\n")
            git(path, "add", ".gitignore", "tracked.txt")
            git(path, "commit", "-qm", "fixture")
        pins = self.repo / "browser/config"
        pins.mkdir(parents=True)
        for name, path in (("brave-core", self.brave), ("chromium", self.chromium), ("v8", self.v8)):
            (pins / f"{name}.rev").write_text(git(path, "rev-parse", "HEAD"))
        overlay = self.repo / "browser/integration/brave/overlay/ignored"
        overlay.mkdir(parents=True)
        (overlay / "overlay.cc").write_text("owned overlay\n")
        git(self.repo, "add", "browser")
        git(self.repo, "commit", "-qm", "pins and overlay")

    def call(self, mode="check", *extra):
        return subprocess.run([sys.executable, str(HELPER), mode, "--repository", str(self.repo),
                               "--brave", str(self.brave), "--receipt", str(self.receipt), *extra],
                              capture_output=True, text=True, check=False)
