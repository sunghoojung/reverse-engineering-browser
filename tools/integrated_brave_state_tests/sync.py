"""Integration sync and interrupted preparation over a recorded checkout."""

import json
import os
import shutil
import subprocess
import sys
import time

from integrated_brave_state_tests.fixture import HELPER, HELPER_FILES, git


class SyncTests:
    def sync_fixture(self, nested=False):
        scripts = self.repo / "scripts"
        scripts.mkdir()
        shutil.copyfile(HELPER.parent.parent / "scripts/sync-browser-integration.sh", scripts / "sync.sh")
        tools = self.repo / "tools"
        tools.mkdir()
        for name in HELPER_FILES:
            shutil.copyfile(HELPER.with_name(name), tools / name)
        patches = self.repo / "browser/integration/brave/patches"
        for folder, value in (("", "Brave"), ("chromium", "Chromium")):
            directory = patches / folder
            directory.mkdir(parents=True, exist_ok=True)
            (directory / "0001.patch").write_text(
                "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n"
                f"@@ -1 +1 @@\n-original\n+{value}\n")
        if nested:
            (patches / "chromium/0002.patch").write_text(
                "diff --git a/v8/tracked.txt b/v8/tracked.txt\n--- a/v8/tracked.txt\n+++ b/v8/tracked.txt\n"
                "@@ -1 +1 @@\n-original\n+nested\n")
        else:
            directory = patches / "v8"
            directory.mkdir()
            (directory / "0001.patch").write_text(
                "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n"
                "@@ -1 +1,2 @@\n-original\n+first\n+context\n"
                "diff --git a/added.txt b/added.txt\nnew file mode 100644\n--- /dev/null\n+++ b/added.txt\n"
                "@@ -0,0 +1 @@\n+owned regression\n")
            (directory / "0002.patch").write_text(
                "diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n"
                "@@ -1,2 +1,2 @@\n-first\n+second\n context\n")
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment["REB_BRAVE_DIRECTORY"] = str(self.brave)
        return lambda: subprocess.run(["bash", str(scripts / "sync.sh")], env=environment,
                                      capture_output=True, text=True, check=False)

    def test_sync_keeps_applied_added_files_and_real_indexes_untouched(self):
        sync = self.sync_fixture()
        first = sync()
        self.assertEqual(first.returncode, 0, first.stderr)
        target = self.v8 / "added.txt"
        stamp = 900_000_000_000_000_000
        os.utime(target, ns=(stamp, stamp))
        second = sync()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertIn("Already applied: V8 patch stack", second.stdout)
        self.assertEqual(target.stat().st_mtime_ns, stamp)
        self.assertEqual(git(self.v8, "diff", "--cached"), "")
        self.assertEqual((self.v8 / "tracked.txt").read_text(), "second\ncontext\n")

    def test_sync_dates_only_the_overlay_files_it_changes(self):
        sync = self.sync_fixture()
        overlay = self.repo / "browser/integration/brave/overlay/ignored"
        for name in ("edited.cc", "mode.sh"):
            (overlay / name).write_text("before\n")
        self.assertEqual(sync().returncode, 0)
        built = time.time_ns()
        targets = {name: self.brave / "ignored" / name for name in ("overlay.cc", "edited.cc", "mode.sh")}
        old = built - 10**12
        for target in targets.values():
            os.utime(target, ns=(old, old))
        # Another source checkout: newer timestamps on equal bytes, an older one on changed bytes.
        (overlay / "edited.cc").write_text("after\n")
        (overlay / "mode.sh").chmod(0o755)
        for name, stamp in (("overlay.cc", built), ("mode.sh", built), ("edited.cc", old - 10**12)):
            os.utime(overlay / name, ns=(stamp, stamp))
        result = sync()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Overlay: wrote 1 of 3 files", result.stdout)
        self.assertEqual(targets["overlay.cc"].stat().st_mtime_ns, old)
        self.assertEqual(targets["mode.sh"].stat().st_mtime_ns, old)
        self.assertEqual(targets["mode.sh"].stat().st_mode & 0o777, 0o755)
        self.assertEqual(targets["edited.cc"].read_text(), "after\n")
        # An object made from the previous bytes must look older than the new ones.
        self.assertGreater(targets["edited.cc"].stat().st_mtime_ns, built)

    def test_sync_refuses_a_linked_overlay_entry_or_destination_before_any_change(self):
        sync = self.sync_fixture()
        overlay = self.repo / "browser/integration/brave/overlay"
        (overlay / "ignored/link.cc").symlink_to("overlay.cc")
        result = sync()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("not a regular file", result.stderr)
        (overlay / "ignored/link.cc").unlink()
        outside = self.root / "outside"
        outside.mkdir()
        (self.brave / "ignored").symlink_to(outside)
        result = sync()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Symlink at an overlay destination", result.stderr)
        self.assertEqual(list(outside.iterdir()), [])
        self.assertEqual((self.v8 / "tracked.txt").read_text(), "original\n")

    def test_sync_refuses_nested_owner_before_any_source_mutation(self):
        result = self.sync_fixture(nested=True)()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("belongs to nested checkout", result.stderr)
        for root in (self.brave, self.chromium, self.v8):
            self.assertEqual((root / "tracked.txt").read_text(), "original\n")

    def guarded_state(self, *arguments):
        receipt = self.repo / "build/integrated-brave-state.json"
        return subprocess.run([sys.executable, str(HELPER), *arguments, "--repository", str(self.repo),
                               "--brave", str(self.brave), "--receipt", str(receipt)],
                              capture_output=True, text=True, check=False)

    def committed_sync_fixture(self):
        sync = self.sync_fixture()
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "sync fixture")
        return sync, self.repo / "build/integrated-brave-state.json"

    def test_interrupted_sync_resumes_from_its_prefix_and_records(self):
        sync, receipt = self.committed_sync_fixture()
        self.assertEqual(self.guarded_state("begin", "--phase", "sync").returncode, 0)
        # Interrupted after the first of two overlapping V8 patches.
        git(self.v8, "apply", str(self.repo / "browser/integration/brave/patches/v8/0001.patch"))
        self.assertIn("Resuming interrupted integration sync", self.guarded_state("check").stdout)
        result = sync()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Applied V8 patches 2 through 2 of 2", result.stdout)
        self.assertEqual((self.v8 / "tracked.txt").read_text(), "second\ncontext\n")
        self.assertFalse(receipt.with_name("integrated-brave-pending.json").exists())
        self.assertEqual(json.loads(receipt.read_text())["integration"], git(self.repo, "rev-parse", "HEAD"))
        self.assertEqual(self.guarded_state("check").returncode, 0)

    def test_interrupted_sync_refuses_an_unrelated_edit(self):
        sync, receipt = self.committed_sync_fixture()
        self.assertEqual(self.guarded_state("begin", "--phase", "sync").returncode, 0)
        git(self.v8, "apply", str(self.repo / "browser/integration/brave/patches/v8/0001.patch"))
        private = self.chromium / "private.txt"
        private.write_text("private edit\n")
        result = sync()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("outside REB overlays", result.stderr)
        self.assertEqual((self.v8 / "tracked.txt").read_text(), "first\ncontext\n")
        self.assertEqual(private.read_text(), "private edit\n")
        self.assertFalse(receipt.exists())

    def test_sync_record_verifies_the_planned_result(self):
        _, receipt = self.committed_sync_fixture()
        self.assertEqual(self.guarded_state("begin", "--phase", "sync").returncode, 0)
        patches = self.repo / "browser/integration/brave/patches"
        for root, name in ((self.brave, "0001.patch"), (self.chromium, "chromium/0001.patch"),
                           (self.v8, "v8/0001.patch"), (self.v8, "v8/0002.patch")):
            git(root, "apply", str(patches / name))
        (self.v8 / "added.txt").write_text("edited during sync\n")
        result = self.guarded_state("record")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differ from the planned stack result: added.txt", result.stderr)
        self.assertFalse(receipt.exists())
        self.assertTrue(receipt.with_name("integrated-brave-pending.json").exists())

    def test_sync_refuses_an_out_of_order_stack_before_any_change(self):
        sync = self.sync_fixture()
        (self.repo / "browser/integration/brave/patches/chromium/0002.patch").write_text(
            "diff --git a/late.txt b/late.txt\nnew file mode 100644\n--- /dev/null\n+++ b/late.txt\n"
            "@@ -0,0 +1 @@\n+late\n")
        git(self.chromium, "apply", str(self.repo / "browser/integration/brave/patches/chromium/0002.patch"))
        result = sync()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not hold an ordered prefix", result.stderr)
        for root in (self.brave, self.chromium, self.v8):
            self.assertEqual((root / "tracked.txt").read_text(), "original\n")
        self.assertFalse((self.v8 / "added.txt").exists())

    def test_direct_sync_of_a_recorded_checkout_records_or_refuses(self):
        sync, receipt = self.committed_sync_fixture()
        self.assertEqual(sync().returncode, 0)
        self.assertEqual(self.guarded_state("record").returncode, 0)
        repeat = sync()
        self.assertEqual(repeat.returncode, 0, repeat.stdout + repeat.stderr)
        self.assertIn("Upstream state record passed", repeat.stdout)
        self.assertEqual(self.guarded_state("check").returncode, 0)
        (self.repo / "uncommitted.txt").write_text("work in progress\n")
        dirty = sync()
        self.assertNotEqual(dirty.returncode, 0)
        self.assertIn("uncommitted changes", dirty.stderr)
        (self.repo / "uncommitted.txt").unlink()
        (self.repo / "browser/integration/brave/patches/chromium/0002.patch").write_text(
            "diff --git a/late.txt b/late.txt\nnew file mode 100644\n--- /dev/null\n+++ b/late.txt\n"
            "@@ -0,0 +1 @@\n+late\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "new integration patch")
        before = receipt.read_bytes()
        changed = sync()
        self.assertNotEqual(changed.returncode, 0)
        self.assertIn("recorded sync state", changed.stderr)
        self.assertFalse((self.chromium / "late.txt").exists())
        self.assertEqual(receipt.read_bytes(), before)

    def test_interrupted_preparation_resumes_only_over_brave_core_copies(self):
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call("begin", "--phase", "prepare").returncode, 0)
        copied = self.chromium / "branding.txt"
        copied.write_bytes((self.brave / ".gitignore").read_bytes())
        result = self.call()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Resuming interrupted Brave preparation; 1 Chromium path", result.stdout)
        (self.chromium / "tracked.txt").write_text("private edit\n")
        result = self.call()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("tracked.txt changed after preparation began", result.stderr)
        (self.chromium / "tracked.txt").write_text("original\n")
        (self.v8 / "tracked.txt").write_text("private edit\n")
        self.assertIn("v8 changed after", self.call().stderr)
        self.assertEqual((self.v8 / "tracked.txt").read_text(), "private edit\n")
