"""advance-patch: one changed patch file over a recorded checkout."""

import importlib.util
import json
import subprocess
import sys
from unittest.mock import patch

from integrated_brave_state_tests.fixture import HELPER, git


class PatchAdvanceTests:
    def patch_advance_fixture(self, two_files=False):
        import difflib
        def patch_text(before, after):
            return "diff --git a/tracked.txt b/tracked.txt\n" + "".join(difflib.unified_diff(
                before.splitlines(keepends=True), after.splitlines(keepends=True),
                fromfile="a/tracked.txt", tofile="b/tracked.txt"))
        directory = self.repo / "browser/integration/brave/patches/chromium"
        directory.mkdir(parents=True)
        (directory / "0001-first.patch").write_text(patch_text("original\n", "first\n"))
        second = patch_text("first\n", "second\n")
        extra = ("diff --git a/extra.txt b/extra.txt\nnew file mode 100644\n"
                 "--- /dev/null\n+++ b/extra.txt\n@@ -0,0 +1 @@\n+old extra\n")
        (directory / "0002-second.patch").write_text(second + (extra if two_files else ""))
        (self.chromium / "tracked.txt").write_text("second\n")
        if two_files:
            (self.chromium / "extra.txt").write_text("old extra\n")
        git(self.repo, "add", "browser")
        git(self.repo, "commit", "-qm", "known overlapping patch stack")
        self.assertEqual(self.call("record").returncode, 0)
        current = self.root / "advanced-source"
        subprocess.check_call(["git", "clone", "-q", str(self.repo), str(current)])
        git(current, "config", "user.name", "Fixture")
        git(current, "config", "user.email", "fixture@example.invalid")
        patch = current / "browser/integration/brave/patches/chromium/0002-second.patch"
        patch.write_text(patch_text("first\n", "fixed\n") +
                         (extra.replace("+old extra", "+new extra") if two_files else ""))
        git(current, "add", "browser")
        git(current, "commit", "-qm", "one-file compatibility fix")
        return current, current / "build/integrated-brave-state.json"

    def advance(self, current, receipt):
        return subprocess.run([sys.executable, str(HELPER), "advance-patch",
                               "--repository", str(current), "--brave", str(self.brave),
                               "--receipt", str(receipt), "--previous-repository", str(self.repo),
                               "--previous-receipt", str(self.receipt)], capture_output=True, text=True)

    def test_patch_advance_reuses_one_file_and_preserves_receipt_and_indexes(self):
        current, receipt = self.patch_advance_fixture()
        before = self.receipt.read_bytes()
        indexes = [git(root, "ls-files", "--stage") for root in (self.brave, self.chromium, self.v8)]
        result = self.advance(current, receipt)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("status: advanced", result.stdout)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "fixed\n")
        self.assertEqual(self.receipt.read_bytes(), before)
        self.assertEqual(indexes, [git(root, "ls-files", "--stage") for root in (self.brave, self.chromium, self.v8)])
        recorded = receipt.read_bytes(), receipt.stat().st_mtime_ns
        self.assertIn("status: already_advanced", self.advance(current, receipt).stdout)
        self.assertEqual((receipt.read_bytes(), receipt.stat().st_mtime_ns), recorded)
        checked = subprocess.run([sys.executable, str(HELPER), "check", "--repository", str(current),
                                  "--brave", str(self.brave), "--receipt", str(receipt)], capture_output=True)
        self.assertEqual(checked.returncode, 0, checked.stderr)

    def test_patch_advance_rejects_unknown_edits_before_mutation(self):
        current, receipt = self.patch_advance_fixture()
        before = self.receipt.read_bytes()
        (self.brave / "tracked.txt").write_text("private edit\n")
        result = self.advance(current, receipt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SOURCE_PATCH_ADVANCE_REFUSED", result.stdout)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertEqual((self.brave / "tracked.txt").read_text(), "private edit\n")
        self.assertEqual(self.receipt.read_bytes(), before)
        self.assertFalse(receipt.exists())

    def test_patch_advance_preflights_all_hunks_before_mutation(self):
        current, receipt = self.patch_advance_fixture()
        patch = current / "browser/integration/brave/patches/chromium/0002-second.patch"
        patch.write_text(patch.read_text().replace("-first", "-wrong"))
        git(current, "add", "browser")
        git(current, "commit", "-qm", "unapplicable fixture")
        before = git(self.chromium, "ls-files", "--stage")
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertEqual(git(self.chromium, "ls-files", "--stage"), before)
        self.assertFalse(receipt.exists())

    def test_patch_advance_rejects_multiple_changed_files(self):
        current, receipt = self.patch_advance_fixture(two_files=True)
        result = self.advance(current, receipt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exactly one existing source-file", result.stdout)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertEqual((self.chromium / "extra.txt").read_text(), "old extra\n")

    def test_patch_advance_preserves_conflicting_receipt_and_symlink(self):
        current, receipt = self.patch_advance_fixture()
        receipt.parent.mkdir()
        receipt.write_text("private receipt")
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        self.assertEqual(receipt.read_text(), "private receipt")
        receipt.unlink()
        target = self.root / "private"
        target.write_text("private value")
        receipt.symlink_to(target)
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        self.assertTrue(receipt.is_symlink())
        self.assertEqual(target.read_text(), "private value")
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")

    def test_patch_advance_rolls_back_on_receipt_failure_and_can_retry(self):
        current, receipt = self.patch_advance_fixture()
        spec = importlib.util.spec_from_file_location("advance_state_fixture", HELPER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        from types import SimpleNamespace
        args = SimpleNamespace(repository=current, brave=self.brave, receipt=receipt,
                               previous_repository=self.repo, previous_receipt=self.receipt,
                               require_clean=False)
        identity = {"integration": git(current, "rev-parse", "HEAD"), "brave": str(self.brave.resolve()),
                    "upstream": module.source_states(current, self.brave)}
        original_write = module.write_receipt
        def fail_receipt(path, value):
            if path == receipt:
                raise OSError("owned fixture write failure")
            original_write(path, value)
        with patch.object(module, "write_receipt", side_effect=fail_receipt):
            with self.assertRaises(OSError):
                module.advance_known_patch(args, identity)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertFalse(receipt.exists())
        self.assertEqual(self.advance(current, receipt).returncode, 0)

    def test_patch_advance_recovers_prepared_applied_file_without_rewriting(self):
        current, receipt = self.patch_advance_fixture()
        self.assertEqual(self.advance(current, receipt).returncode, 0)
        audit_path = receipt.with_name("integrated-brave-patch-advance.json")
        audit = json.loads(audit_path.read_text())
        audit["status"] = "prepared"
        audit.pop("source_after", None)
        audit_path.write_text(json.dumps(audit))
        receipt.unlink()
        timestamp = (self.chromium / "tracked.txt").stat().st_mtime_ns
        result = self.advance(current, receipt)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((self.chromium / "tracked.txt").stat().st_mtime_ns, timestamp)
        self.assertTrue(receipt.exists())

    def test_patch_advance_recovery_preserves_new_unknown_edit(self):
        current, receipt = self.patch_advance_fixture()
        self.assertEqual(self.advance(current, receipt).returncode, 0)
        audit_path = receipt.with_name("integrated-brave-patch-advance.json")
        audit = json.loads(audit_path.read_text())
        audit["status"] = "prepared"
        audit_path.write_text(json.dumps(audit))
        receipt.unlink()
        (self.chromium / "tracked.txt").write_text("private later edit\n")
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "private later edit\n")
        self.assertFalse(receipt.exists())

    def test_patch_advance_rejects_pin_or_overlay_changes(self):
        current, receipt = self.patch_advance_fixture()
        pin = current / "browser/config/v8.rev"
        before = pin.read_text()
        pin.write_text("wrong pin")
        git(current, "add", "browser")
        git(current, "commit", "-qm", "wrong pin fixture")
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        pin.write_text(before)
        overlay = current / "browser/integration/brave/overlay/ignored/overlay.cc"
        overlay.write_text("changed overlay")
        git(current, "add", "browser")
        git(current, "commit", "-qm", "overlay change fixture")
        self.assertNotEqual(self.advance(current, receipt).returncode, 0)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertFalse(receipt.exists())

    def test_patch_advance_preserves_concurrent_destination_edit(self):
        current, receipt = self.patch_advance_fixture()
        spec = importlib.util.spec_from_file_location("advance_concurrent_fixture", HELPER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        from types import SimpleNamespace
        args = SimpleNamespace(repository=current, brave=self.brave, receipt=receipt,
                               previous_repository=self.repo, previous_receipt=self.receipt,
                               require_clean=False)
        identity = {"integration": git(current, "rev-parse", "HEAD"), "brave": str(self.brave.resolve()),
                    "upstream": module.source_states(current, self.brave)}
        original_atomic = module.atomic_source
        def concurrent_edit(path, content, mode):
            original_atomic(path, content, mode)
            path.write_text("private concurrent edit\n")
        with patch.object(module, "atomic_source", side_effect=concurrent_edit):
            with self.assertRaises(ValueError):
                module.advance_known_patch(args, identity)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "private concurrent edit\n")
        audit = json.loads(receipt.with_name("integrated-brave-patch-advance.json").read_text())
        self.assertEqual(audit["status"], "needs_review")
        self.assertFalse(receipt.exists())
        # Restoring familiar bytes does not explain the preserved edit.
        (self.chromium / "tracked.txt").write_text("second\n")
        result = self.advance(current, receipt)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("needs review", result.stdout)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertFalse(receipt.exists())

    def test_patch_advance_serializes_checkout_updates(self):
        from brave_patch_advance import exclusive_source_update
        current, receipt = self.patch_advance_fixture()
        with exclusive_source_update(self.brave):
            result = self.advance(current, receipt)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("patch advancement holds", result.stdout)
            self.assertEqual((self.chromium / "tracked.txt").read_text(), "second\n")
        self.assertEqual(self.advance(current, receipt).returncode, 0)
