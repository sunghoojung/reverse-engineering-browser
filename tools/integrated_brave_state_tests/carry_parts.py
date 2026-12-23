"""The parts of a carry that need no Git checkout: Siso's records, the disk measure and the disk watch."""

import contextlib
import io
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from integrated_brave_state_tests.carry import brave_carry, deps_log
from integrated_brave_state_tests.fixture import HELPER


MIB = 1024 * 1024


class CarryParts(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.old, self.new = self.root / "build-old", self.root / "build-new"
        self.output = self.old / "src/out/Component_arm64"
        self.output.mkdir(parents=True)

    def write(self, name, data, mode=0o644):
        path = self.output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data if isinstance(data, bytes) else data.encode())
        path.chmod(mode)
        return path

    @unittest.skipUnless(shutil.which("zstd"), "zstd is not installed")
    def test_compressed_siso_state_is_renamed_and_read(self):
        state = self.write(".siso_fs_state", brave_carry.zstd((), f"\x20{self.old}/src/a\x12".encode() * 1000))
        self.assertTrue(state.read_bytes().startswith(brave_carry.ZSTD_MAGIC))
        brave_carry.check_siso_state(self.old)
        with self.assertRaisesRegex(ValueError, "used the previous workspace.*siso_fs_state"):
            brave_carry.check_own_names(self.old, str(self.old))
        self.assertEqual(brave_carry.rename_root(self.old, self.old, self.new)["records"], 1000)
        self.assertEqual(brave_carry.zstd(("-d",), state.read_bytes()), f"\x20{self.new}/src/a\x12".encode() * 1000)
        brave_carry.check_own_names(self.old, str(self.root / "build-abc"))

    def test_rename_changes_only_the_folder_itself_and_only_its_records(self):
        longer = f"{self.old}-2/src/a {self.old}.bak {self.old}2"
        manifest = self.write("build.ninja", f"root = {self.old}\ncommand = {self.old}/src/a {longer}\n")
        binary = self.write("libbase.dylib", f"{self.old}/src/debug-map")
        kept = self.write("obj/a.ninja", "nothing to rename\n")
        before = [(path, path.read_bytes(), path.stat().st_mtime_ns) for path in (binary, kept)]
        links = {"inside": f"{self.old}/src/a", "root": str(self.old), "beside": f"{self.old}-2/a", "relative": "a"}
        for name, target in links.items():
            (self.output / name).symlink_to(target)
        self.assertEqual(brave_carry.rename_root(self.old, self.old, self.new), {"records": 0, "files": 1, "links": 2})
        self.assertEqual(manifest.read_text(), f"root = {self.new}\ncommand = {self.new}/src/a {longer}\n")
        self.assertEqual([(path, path.read_bytes(), path.stat().st_mtime_ns) for path, _, _ in before], before)
        self.assertEqual({name: os.readlink(self.output / name) for name in links}, {
            **links, "inside": f"{self.new}/src/a", "root": str(self.new)})

    def test_a_record_of_the_previous_workspace_is_found_in_every_form(self):
        previous = self.root / "build-abc"
        self.write("libbase.dylib", f"{previous}/src/debug-map")
        self.write("build.ninja", f"command = {previous}-2/src/tool\n")
        brave_carry.check_own_names(self.old, str(previous))
        for name, data in ((".siso_fs_state", f"\x12{previous}/src/a\x18"), (".siso_deps", f"{previous}/src/a"),
                           ("obj/a.ninja", f"root = {previous}\n"), ("gen/a.d", f"a.h: {previous}/src/a.h\n"),
                           ("gen/b.d", "b.h: ../../../../build-abc/src/b.h\n")):
            path = self.write(name, data)
            with self.subTest(name), self.assertRaisesRegex(ValueError, f"used the previous workspace.*{name} names "):
                brave_carry.check_own_names(self.old, str(previous))
            path.unlink()
        (self.output / "link").symlink_to(previous / "src/a")
        with self.assertRaisesRegex(ValueError, "link names"):
            brave_carry.check_own_names(self.old, str(previous))

    def test_measure_counts_reached_objects_and_every_linked_file(self):
        def measured(sources, since=None):
            return brave_carry.rewritten(self.output, sources, since)

        self.write("obj/a/reached.o", b"o" * MIB)
        self.write("obj/a/other.o", b"o" * MIB)
        self.write("obj/gn/any.o", b"o" * MIB)
        self.write("libbase.dylib", b"l" * 2 * MIB, 0o755)
        self.write("gen/tables.h", b"t" * MIB)
        self.write(".siso_deps", deps_log({
            "obj/a/reached.o": ["../../brave/a.h", "../../b.h"], "obj/a/other.o": ["../../b.h"],
            "obj/gn/any.o": ["../../b.h"]}))
        slack = 64  # A filesystem allocates in blocks.
        for sources, mebibytes, objects in (([], 2, 0), (["brave/a.h"], 3, 1), (["b.h"], 5, 3), (["gn/BUILD.gn"], 3, 1),
                                            (["never/read.h"], 2, 0)):
            with self.subTest(sources):
                result = measured(sources)
                self.assertAlmostEqual(result["kib"], mebibytes * 1024, delta=slack)
                self.assertEqual((result["objects"], result["largest_kib"]), (objects, 2048))
        # A resumed build does not count what it already made again.
        now = time.time_ns()
        for path in self.output.rglob("*"):
            os.utime(path, ns=(now - 10**10, now - 10**10))
        os.utime(self.output / "obj/a/reached.o", ns=(now, now))
        self.assertAlmostEqual(measured(["brave/a.h"], now - 10**9)["kib"], 2048, delta=slack)
        # Without a readable log every output may be written again.
        damaged = bytearray((self.output / ".siso_deps").read_bytes())
        damaged[16 + 4 + 16] ^= 1  # The checksum after the size and the name of the first path.
        for data in (b"another format", bytes(damaged)):
            self.write(".siso_deps", data)
            self.assertGreater(measured([])["kib"], 6 * 1024 - slack)
        (self.output / ".siso_deps").unlink()
        self.assertGreater(measured([])["kib"], 6 * 1024 - slack)

    def test_reserve_keeps_room_for_the_links_in_progress(self):
        small, large = ({"kib": 7, "objects": 1, "largest_kib": size} for size in (1024, 1024 * 1024))
        self.assertEqual(brave_carry.required_kib(small), 7 + 10 * brave_carry.GIB)
        self.assertEqual(brave_carry.required_kib(large), 7 + 15 * brave_carry.GIB)

    def watch(self, script, free, linking):
        """Run a shell script under the watch; `free` and `linking` answer each look at the disk."""
        with contextlib.redirect_stderr(io.StringIO()):
            return brave_carry.run_watched(["sh", "-c", script], self.root, 100, interval=0.05,
                                           free=lambda _: free(), linking=lambda _: linking(),
                                           patience=(2, 2, 2))

    def test_watch_returns_the_status_of_a_step_that_fits(self):
        for status in (0, 7):
            self.assertEqual(self.watch(f"sleep 0.2; exit {status}", lambda: 100, lambda: False), status)

    def test_watch_stops_between_links_and_ends_the_whole_step(self):
        looks = []

        def linking():
            looks.append(time.monotonic())
            return len(looks) < 4

        child = self.root / "child"
        started = time.monotonic()
        with self.assertRaisesRegex(ValueError, "stopped between links.*run the same command again"):
            self.watch(f"sleep 60 & echo $! > '{child}'; wait", lambda: 99, linking)
        self.assertEqual(len(looks), 4)  # The link that was running at the first looks ended first.
        self.assertLess(time.monotonic() - started, 30)
        # A shell's background process ignores the first signal; the step is not over while it runs.
        with self.assertRaises(ProcessLookupError):
            os.kill(int(child.read_text()), 0)

    def test_watch_lets_a_stopped_step_save_its_state(self):
        saved, started = self.root / "saved", self.root / "started"
        builder = self.root / "builder.py"
        builder.write_text(
            "import pathlib, signal, sys, time\n"
            "def save(*_):\n    time.sleep(0.5)\n    pathlib.Path(sys.argv[1]).write_text('state\\n')\n    sys.exit()\n"
            "signal.signal(signal.SIGINT, save)\npathlib.Path(sys.argv[2]).touch()\ntime.sleep(60)\n")
        with self.assertRaisesRegex(ValueError, "stopped between links"):
            self.watch(f"trap 'exit 1' INT; '{sys.executable}' '{builder}' '{saved}' '{started}' & wait",
                       lambda: 99 if started.exists() else 100, lambda: False)
        self.assertEqual(saved.read_text(), "state\n")

    def test_watch_interrupts_a_link_only_when_the_reserve_for_links_is_used_up(self):
        with self.assertRaisesRegex(ValueError, "stopped during a link"):
            self.watch("sleep 60", lambda: 50, lambda: True)

    def test_watch_passes_an_interruption_on(self):
        interrupt = threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT))
        interrupt.start()
        self.addCleanup(interrupt.cancel)
        previous = signal.getsignal(signal.SIGINT)
        self.assertEqual(self.watch("trap 'exit 9' INT; while :; do sleep 0.05; done", lambda: 100, lambda: False), 9)
        self.assertEqual(signal.getsignal(signal.SIGINT), previous)

    def test_link_is_recognized_below_the_step(self):
        driver = self.root / "linker_driver.py"
        driver.write_text("import time\ntime.sleep(60)\n")
        step = subprocess.Popen(["sh", "-c", f"'{sys.executable}' '{driver}' & wait"], start_new_session=True)
        self.addCleanup(step.wait)
        self.addCleanup(os.killpg, step.pid, signal.SIGKILL)
        for _ in range(100):
            if brave_carry.link_running(step.pid):
                break
            time.sleep(0.05)
        else:
            self.fail("The link was not found")
        other = subprocess.Popen(["sleep", "60"])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        self.assertFalse(brave_carry.link_running(other.pid))

    def test_checkout_that_was_not_carried_runs_the_plain_command(self):
        repository = self.root / "repository"
        subprocess.check_call(["git", "init", "-q", str(repository)])
        subprocess.check_call(["git", "-C", str(repository), "-c", "user.name=Fixture", "-c",
                               "user.email=fixture@example.invalid", "commit", "-q", "--allow-empty", "-m", "empty"])
        result = subprocess.run([sys.executable, str(HELPER.with_name("brave_carry.py")), "run", "--repository",
                                 str(repository), "--brave", str(self.old / "src/brave"), "--reserve", "--",
                                 "sh", "-c", "printf 'plain %s' \"$1\"; exit 5", "sh", "--"],
                                capture_output=True, text=True, check=False)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (5, "plain --", ""))
