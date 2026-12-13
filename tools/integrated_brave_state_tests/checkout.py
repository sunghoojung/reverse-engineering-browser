"""Checking and recording a checkout, its receipts and its disk reserve."""

import importlib.util
import json
import subprocess
from unittest.mock import patch

from integrated_brave_state_tests.fixture import HELPER, git


class CheckoutTests:
    def test_clean_and_recorded_repeat(self):
        self.assertEqual(self.call().returncode, 0)
        (self.brave / "tracked.txt").write_text("known integration\n")
        self.assertEqual(self.call("record").returncode, 0)
        before = self.receipt.read_bytes()
        self.assertEqual(self.call().returncode, 0)
        self.assertEqual(self.receipt.read_bytes(), before)
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)

    def test_dirty_tracked_upstream_preserved(self):
        self.assertEqual(self.call("record").returncode, 0)
        for path in (self.brave, self.chromium, self.v8):
            with self.subTest(path=path):
                target = path / "tracked.txt"
                target.write_text("user edit\n")
                self.assertNotEqual(self.call().returncode, 0)
                self.assertEqual(target.read_text(), "user edit\n")
                target.write_text("original\n")

    def test_untracked_collision_and_ignored_overlay(self):
        (self.brave / "new.cc").write_text("private edit\n")
        self.assertNotEqual(self.call().returncode, 0)
        (self.brave / "new.cc").unlink()
        target = self.brave / "ignored/overlay.cc"
        target.parent.mkdir()
        target.write_text("known integration\n")
        self.assertNotEqual(self.call().returncode, 0)
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call().returncode, 0)
        target.write_text("private edit\n")
        self.assertNotEqual(self.call().returncode, 0)
        self.assertEqual(target.read_text(), "private edit\n")

    def test_ignored_siso_collision_content_and_mode(self):
        target = self.chromium / "build/config/siso/brave_siso_config.star"
        target.parent.mkdir(parents=True)
        target.write_text("known generated integration")
        self.assertNotEqual(self.call().returncode, 0)
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call().returncode, 0)
        target.chmod(0o755)
        self.assertNotEqual(self.call().returncode, 0)
        target.chmod(0o644)
        target.write_text("private generated-file edit")
        self.assertNotEqual(self.call().returncode, 0)
        self.assertEqual(target.read_text(), "private generated-file edit")

    def test_mismatch_and_symlink_are_rejected(self):
        git(self.brave, "commit", "--allow-empty", "-qm", "wrong pin")
        self.assertNotEqual(self.call().returncode, 0)
        git(self.brave, "checkout", "-q", "HEAD~1")
        (self.brave / "ignored").symlink_to(self.root, target_is_directory=True)
        self.assertNotEqual(self.call().returncode, 0)

    def completed_browser_fixture(self):
        output = self.chromium / "out/Component_arm64"
        executable = output / "Brave Browser.app/Contents/MacOS/Brave Browser"
        executable.parent.mkdir(parents=True)
        executable.write_text("completed browser fixture")
        executable.chmod(0o755)
        (output / "args.gn").write_text("is_component_build = true\n")
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call("complete").returncode, 0)
        return executable

    def test_make_clean_keeps_integrated_receipts(self):
        build = self.root / "clean-build"
        (build / "obj").mkdir(parents=True)
        (build / "obj/demo.o").write_text("object")
        kept = ["integrated-brave-patch-before.bin", "integrated-brave-pending.json",
                "integrated-brave-state.json"]
        for name in kept:
            (build / name).write_text(name)
        command = ["make", "--no-print-directory", "-C", str(HELPER.parent.parent),
                   f"BUILD_DIR={build}", "clean"]
        subprocess.run(command, check=True, capture_output=True)
        self.assertEqual(sorted(path.name for path in build.iterdir()), kept)
        for name in kept:
            (build / name).unlink()
        subprocess.run(command, check=True, capture_output=True)
        self.assertFalse(build.exists())

    def test_first_incomplete_and_unproven_build_disk_reserve(self):
        first = str(150 * 1024 * 1024)
        self.assertEqual(self.call("reserve").stdout.strip(), first)
        output = self.chromium / "out/Component_arm64"
        output.mkdir(parents=True)
        (output / "args.gn").write_text("partial build")
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call("reserve").stdout.strip(), first)
        self.assertNotEqual(self.call("complete").returncode, 0)

    def test_valid_repeat_init_and_changed_output_reserves(self):
        executable = self.completed_browser_fixture()
        self.assertEqual(self.call("reserve").stdout.strip(), str(50 * 1024 * 1024))
        self.assertEqual(self.call("reserve", "--require-clean").stdout.strip(),
                         str(150 * 1024 * 1024))
        args = self.chromium / "out/Component_arm64/args.gn"
        original_args = args.read_text()
        args.write_text("changed output configuration")
        self.assertEqual(self.call("reserve").stdout.strip(), str(150 * 1024 * 1024))
        args.write_text(original_args)
        self.assertEqual(self.call("reserve").stdout.strip(), str(50 * 1024 * 1024))
        executable.write_text("changed browser")
        self.assertEqual(self.call("reserve").stdout.strip(), str(150 * 1024 * 1024))

    def test_stale_source_completion_uses_first_build_reserve(self):
        self.completed_browser_fixture()
        git(self.repo, "commit", "--allow-empty", "-qm", "new integration")
        self.assertEqual(self.call("reserve").stdout.strip(), str(150 * 1024 * 1024))

    def test_repeat_reserve_size_and_invalid_measurement(self):
        spec = importlib.util.spec_from_file_location("brave_state", HELPER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with patch.object(module.subprocess, "check_output", return_value="104857600 output"):
            self.assertEqual(module.repeat_reserve_kib("output"), 100 * 1024 * 1024)
        for value in ("", "invalid output", "-1 output", "0 output"):
            with self.subTest(value=value), patch.object(module.subprocess, "check_output",
                                                         return_value=value):
                with self.assertRaises(ValueError):
                    module.repeat_reserve_kib("output")

    def test_receipt_does_not_follow_temporary_collision(self):
        private_file = self.root / "private.txt"
        private_file.write_text("preserve me")
        self.receipt.with_suffix(".tmp").symlink_to(private_file)
        self.assertEqual(self.call("record").returncode, 0)
        self.assertEqual(private_file.read_text(), "preserve me")
        self.assertEqual(self.receipt.stat().st_mode & 0o777, 0o600)

    def test_stale_receipt_identity(self):
        (self.brave / "tracked.txt").write_text("known integration\n")
        self.assertEqual(self.call("record").returncode, 0)
        receipt = json.loads(self.receipt.read_text())
        receipt["integration"] = "stale"
        self.receipt.write_text(json.dumps(receipt))
        self.assertNotEqual(self.call().returncode, 0)
