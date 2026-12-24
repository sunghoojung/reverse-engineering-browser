#!/usr/bin/env python3
"""The replay program of a release, with synthetic files: what its ZIP may hold, which
browser it belongs to, and how the release scripts fetch it. No download, no browser
and no replay; the packer's own replay is run by whoever makes a release."""
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))
import replay_package as package  # noqa: E402
from replay_package import Refused  # noqa: E402
import replay_package_fixture as fixture  # noqa: E402

ROOT = TOOLS.parent
SCRIPT = "scripts/prepare-release-brave.sh"
SOURCE_URL = "https://github.com/sunghoojung/reverse-engineering-browser/releases/download/brave-test"
BRAVE = "Brave-Browser-Development-v0.6.1-macos-arm64"
REPLAY = "reb-replay-v0.6.1-macos-arm64.zip"
# Stands for curl: gives the files of $ASSETS, and says that it was asked.
CURL = """#!/usr/bin/env bash
while (($#)); do
  case "$1" in -o) out="$2"; shift ;; https://*) url="$1" ;; esac
  shift
done
echo "${url##*/}" >>"$ASSETS/asked"
cp "$ASSETS/${url##*/}" "$out"
"""
DITTO = """#!/usr/bin/env python3
import sys, zipfile
zipfile.ZipFile(sys.argv[-2]).extractall(sys.argv[-1])
"""


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), TOOLS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Temporary(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.folder = self.root / "made/reb-replay"
        self.record = fixture.write_folder(self.folder)

    def refused(self, about, call, *arguments):
        with self.assertRaisesRegex(Refused, about):
            call(*arguments)


class Package(Temporary):
    def test_the_same_files_give_the_same_zip_and_come_back_whole(self):
        archive = fixture.write_archive(self.folder, self.root)
        (self.root / "again").mkdir()
        os.utime(self.folder / "window.json", (1, 1))
        again = fixture.write_archive(self.folder, self.root / "again")
        self.assertEqual(archive.read_bytes(), again.read_bytes())
        with self.assertRaises(FileExistsError):
            package.write_archive(self.folder, archive)
        self.assertEqual(package.unpack(archive, self.root / "into"), self.record)
        made = self.root / "into/reb-replay"
        self.assertEqual(package.check_folder(made), self.record)
        self.assertEqual({path.name for path in made.iterdir()}, {package.RECORD, *package.FILES})
        self.assertTrue(os.access(made / "reb-replay", os.X_OK))
        self.assertFalse(os.access(made / "window.json", os.X_OK))
        self.refused("is there already", package.unpack, archive, self.root / "into")

    def test_a_folder_that_is_not_what_its_record_says_is_refused(self):
        def changed(name):
            path = self.folder / name
            path.write_bytes(path.read_bytes().swapcase())

        cases = {
            "snapshot_blob.bin is not the file": lambda: changed("snapshot_blob.bin"),
            "reb-replay is not the file": lambda: changed("reb-replay"),
            "it lacks icudtl.dat": lambda: (self.folder / "icudtl.dat").unlink(),
            "it lacks worker.json": lambda: (self.folder / "worker.json").unlink(),
            "it also has extra.json": lambda: (self.folder / "extra.json").write_text("{}"),
            "There is no replay-program.json": lambda: (self.folder / package.RECORD).unlink(),
            "is no JSON": lambda: (self.folder / package.RECORD).write_text("{"),
            "window.json is no regular file": lambda: self.linked("window.json"),
            "cannot be run": lambda: os.chmod(self.folder / "reb-replay", 0o644),
            "no valid sources": lambda: fixture.write_record(self.folder, {**self.record, "sources": "0" * 8}),
            "does not name the V8 patches": lambda: fixture.write_record(self.folder, {**self.record, "v8_patches": []}),
            "does not name exactly the files": lambda: fixture.write_record(self.folder, {**self.record, "files": {}}),
        }
        for about, damage in cases.items():
            with self.subTest(about):
                shutil.rmtree(self.folder)
                fixture.write_folder(self.folder)
                damage()
                self.refused(about, package.check_folder, self.folder)
                self.refused(about, package.write_archive, self.folder, self.root / "out.zip")
        self.assertFalse((self.root / "out.zip").exists())

    def linked(self, name):
        (self.folder / name).rename(self.root / name)
        (self.folder / name).symlink_to(self.root / name)

    def test_a_zip_that_holds_anything_else_is_refused(self):
        def rewritten(change):
            path = self.root / REPLAY
            path.unlink(missing_ok=True)
            fixture.write_archive(self.folder, self.root)
            with zipfile.ZipFile(path) as old:
                files = [(entry, old.read(entry)) for entry in old.infolist()]
            with zipfile.ZipFile(path, "w") as new:
                for entry, data in change(files):
                    new.writestr(entry, data)
            return path

        def link(files):
            files[1][0].external_attr = 0o120777 << 16
            return files

        cases = {
            "holds more than": lambda files: [*files, ("../escape", b"x")],
            "it also has more/file": lambda files: [*files, ("reb-replay/more/file", b"x")],
            "it lacks LICENSES.txt": lambda files: files[1:],
            "is no regular file": link,
        }
        for about, change in cases.items():
            with self.subTest(about):
                path = rewritten(change)
                self.refused(about, package.check_archive, path)
                self.refused(about, package.unpack, path, self.root / "into")
        with self.assertWarns(UserWarning):
            path = rewritten(lambda files: [*files, files[0]])
        self.refused("is in the ZIP twice", package.check_archive, path)
        self.assertFalse((self.root / "into").exists())
        other = self.root / "reb-replay-v0.6.0-macos-arm64.zip"
        path = rewritten(lambda files: files)
        path.rename(other)
        self.refused("holds the replay program of v0.6.1", package.check_archive, other)
        other.write_bytes(b"no archive")
        self.refused("cannot be read as a ZIP", package.check_archive, other)

    def test_only_the_browser_it_was_built_with_is_its_browser(self):
        browser = {"release": "v0.6.1", "build_source_commit": "b" * 40, "app_cdhash": "c" * 40, "pins": fixture.PINS}
        package.belongs(self.record, browser)
        for name, value in {"build_source_commit": "e" * 40, "app_cdhash": "e" * 40, "release": "v0.6.0",
                            "pins": {**fixture.PINS, "v8": "20ad8d002c17"}}.items():
            with self.subTest(name):
                self.refused("of another browser build", package.belongs, self.record, {**browser, name: value})
        self.refused("does not record this replay program", package.recorded, self.record, browser)
        entry = {"replay_program": {"record": {**self.record, "sources": "11111111"}}}
        self.refused("does not record this replay program", package.recorded, self.record, {**browser, **entry})
        package.recorded(self.record, {**browser, "replay_program": {"record": self.record}})


class Packer(Temporary):
    """What the packer refuses before it has the program play anything."""

    def setUp(self):
        super().setUp()
        self.packer = load("package-replay-program")
        self.dumps = self.root / "dumps"
        self.dumps.mkdir()
        (self.dumps / "browser.json").write_text(json.dumps({"app_cdhash": "c" * 40}))
        for name, collected in self.packer.COLLECTED.items():
            self.dump(collected, package.GLOBALS[name])

    def dump(self, name, of, roots=("performance.memory", "webgl.WEBGL_compressed_texture_pvrtc", "webgl2.EXT_a")):
        (self.dumps / name).write_text(json.dumps(
            {"schema": "reb-global-shape-v1", "exposure": {"global": of}, "roots": dict.fromkeys(roots, 1),
             "objects": [[], []]}))

    def test_dumps_of_this_browser_are_taken_under_the_names_a_job_looks_for(self):
        found = self.packer.dumps(self.dumps, "c" * 40)
        self.assertEqual(list(found), list(package.GLOBALS))
        self.assertEqual(found["window.json"][0], (self.dumps / "full.json").read_bytes())
        self.assertEqual(found["window.json"][1], {"objects": 2, "webgl_extensions": 2})
        self.assertEqual(found["audio-worklet.json"][1], {"objects": 2})

    def test_dumps_of_another_browser_or_machine_are_refused(self):
        self.refused("made in another browser", self.packer.dumps, self.dumps, "d" * 40)
        cases = {
            "worker.json is of Window": ("worker.json", "Window"),
            "made without --constants": ("full.json", "Window", ("document",)),
            "without a graphics processor of Apple": ("full.json", "Window", ("performance.memory", "webgl.EXT_a")),
        }
        for about, dump in cases.items():
            with self.subTest(about):
                self.dump(*dump)
                self.refused(about, self.packer.dumps, self.dumps, "c" * 40)
                self.dump("full.json", "Window")
                self.dump("worker.json", "DedicatedWorkerGlobalScope")
        (self.dumps / "service-worker.json").unlink()
        self.refused("service-worker.json is no dump", self.packer.dumps, self.dumps, "c" * 40)
        (self.dumps / "browser.json").unlink()
        self.refused("does not say in browser.json", self.packer.dumps, self.dumps, "c" * 40)

    def test_the_program_has_to_match_the_recording_and_be_of_its_v8(self):
        session = self.root / "session"
        (session / "recording-replays/3").mkdir(parents=True)
        launcher = self.root / "tools/replay-recording.py"
        launcher.parent.mkdir()
        self.packer.ROOT = self.root

        def play(*reports, code=0):
            """A launcher that leaves these reports, each a run and what it compared."""
            launcher.write_text(
                "import json, os, sys\n"
                "folder = sys.argv[sys.argv.index('--session') + 1] + '/recording-replays/'\n"
                f"for number, (kind, sources) in enumerate({reports!r}, 4):\n"
                "    os.mkdir(folder + str(number))\n"
                "    json.dump({'thread_kind': kind, 'verdict': 'matched'}, open(folder + f'{number}/run.json', 'w'))\n"
                "    report = {'v8': '15.7.112.43', **({'sources': sources} if sources else {})}\n"
                "    json.dump(report, open(folder + f'{number}/replay.json', 'w'))\n"
                f"print('what the program says')\nsys.exit({code})\n")
            try:
                return self.packer.played(self.folder, session)
            finally:
                # What was there stays, and what this made goes.
                self.assertEqual(os.listdir(session / "recording-replays"), ["3"])

        same = {"recorded": "a19ba7a2", "program": "a19ba7a2"}
        self.assertEqual(play((1, same), (2, same)), ("a19ba7a2", "15.7.112.43", [
            {"thread_kind": 1, "verdict": "matched"}, {"thread_kind": 2, "verdict": "matched"}]))
        for about, reports, code in [
                ("does not match the recording of --session: what the program says", [(1, same)], 3),
                ("the program has 2b2b2b2b, the recording a19ba7a2", [(1, {**same, "program": "2b2b2b2b"})], 0),
                ("the recording None", [(1, {**same, "recorded": None})], 0),
                ("older than V8 patch 0056", [(1, None)], 0),
                ("no document's thread", [(2, same)], 0)]:
            with self.subTest(about), self.assertRaisesRegex(Refused, about):
                play(*reports, code=code)

    def test_nothing_runs_without_the_confirmation(self):
        arguments = ["v0.6.1", "--build", str(self.root), "--source-commit", "b" * 40, "--browser", str(self.root),
                     "--globals", str(self.dumps), "--session", str(self.root), "--output", str(self.root / "out")]
        self.refused("runs the page's recorded code again", self.packer.main, arguments)
        self.refused("has no reb-replay, icudtl.dat", self.packer.main, [*arguments, "--confirm-offline-execution"])
        self.assertFalse((self.root / "out").exists())


class Provenance(Temporary):
    def test_the_record_takes_only_the_program_of_its_browser(self):
        writer = load("write-brave-provenance")
        archive = fixture.write_archive(self.folder, self.root)
        browser = {"release": "v0.6.1", "build_source_commit": "b" * 40, "app_cdhash": "c" * 40, "pins": fixture.PINS}
        self.assertEqual(writer.replay_program(archive, browser), fixture.provenance_entry(archive, self.record))
        self.refused("another build_source_commit", writer.replay_program, archive,
                     {**browser, "build_source_commit": "e" * 40})


class Prepare(Temporary):
    """scripts/prepare-release-brave.sh with a download, an extractor and a codesign of its own."""

    def setUp(self):
        super().setUp()
        self.checkout = self.root / "checkout"
        for path in (SCRIPT, "tools/replay_package.py"):
            (self.checkout / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / path, self.checkout / path)
        plist = self.checkout / "apps/research-ui/macos/Info.plist"
        plist.parent.mkdir(parents=True)
        plist.write_bytes(plistlib.dumps({"CFBundleShortVersionString": "0.6.1"}))
        self.assets = self.root / "assets"
        self.assets.mkdir()
        with zipfile.ZipFile(self.assets / f"{BRAVE}.zip", "w") as archive:
            entry = zipfile.ZipInfo("Brave Browser Development.app/Contents/MacOS/Brave Browser Development")
            archive.writestr(entry, "#!/bin/sh\necho 157.1.99.57\n")
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, text in {
                "curl": CURL, "ditto": DITTO,
                "codesign": f"#!/bin/sh\n[ \"$1\" = --verify ] && exec chmod -R u+x \"$4\"\necho CDHash={'c' * 40} >&2\n",
                "uname": "#!/bin/sh\n[ \"$1\" = -m ] && echo arm64 || echo Darwin\n"}.items():
            (self.bin / name).write_text(text)
            os.chmod(self.bin / name, 0o755)
        self.git("init", "-q")
        self.git("add", "tools")
        self.git("commit", "-q", "--no-verify", "-m", "Browser build source")
        self.build = self.git("rev-parse", "HEAD")
        shutil.rmtree(self.folder)
        self.record = fixture.write_folder(self.folder, build_source_commit=self.build)
        self.archive = fixture.write_archive(self.folder, self.assets)
        self.provenance(replay_program=fixture.provenance_entry(self.archive, self.record))
        self.pin(replay_sha256=package.digest_file(self.archive))

    def git(self, *arguments):
        environment = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        return subprocess.run(
            ["git", "-c", "user.name=Synthetic", "-c", "user.email=synthetic@example.invalid", *arguments],
            cwd=self.checkout, env=environment, check=True, capture_output=True, text=True).stdout.strip()

    def provenance(self, **more):
        (self.assets / f"{BRAVE}.provenance.json").write_text(json.dumps(
            {"release": "v0.6.1", "build_source_commit": self.build, "app_cdhash": "c" * 40, "pins": fixture.PINS, **more}))

    def pin(self, **values):
        values = {"brave_name": BRAVE, "source_url": SOURCE_URL,
                  "brave_sha256": package.digest_file(self.assets / f"{BRAVE}.zip"),
                  "provenance_sha256": package.digest_file(self.assets / f"{BRAVE}.provenance.json"),
                  "build_source": self.build, **values}
        path = self.checkout / SCRIPT
        block = "".join(f"readonly {name}={value}\n" for name, value in values.items())
        path.write_text(re.sub(r"(# BEGIN reviewed paired browser pin\n).*(# END)", lambda found: found[1] + block + found[2],
                               path.read_text(), flags=re.DOTALL))

    def prepare(self, *arguments):
        (self.assets / "asked").write_text("")
        run = subprocess.run(["bash", str(self.checkout / SCRIPT), *arguments], capture_output=True, text=True,
                             env={**os.environ, "PATH": f"{self.bin}:{os.environ['PATH']}", "ASSETS": str(self.assets)})
        self.assertEqual([path.name for path in (self.checkout / "build").glob("*.partial.*")], [], "It left something")
        return run

    def asked(self):
        return (self.assets / "asked").read_text().split()

    def test_a_pinned_program_is_unpacked_for_the_application_and_checked_again(self):
        run = self.prepare()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(self.asked(), [f"{BRAVE}.zip", f"{BRAVE}.provenance.json", REPLAY])
        made = self.checkout / "build/release-pair/replay/reb-replay"
        self.assertEqual(package.check_folder(made), self.record)
        run = self.prepare()
        self.assertEqual((run.returncode, self.asked()), (0, []), run.stderr)
        (made / "worker.json").write_text("{}")
        run = self.prepare()
        self.assertEqual(run.returncode, 1)
        self.assertIn("worker.json is not the file", run.stderr)

    def test_a_pin_without_a_program_prepares_the_browser_alone(self):
        self.provenance()
        self.pin(replay_sha256="none")
        run = self.prepare()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(self.asked(), [f"{BRAVE}.zip", f"{BRAVE}.provenance.json"])
        self.assertFalse((self.checkout / "build/release-pair/replay").exists())
        run = self.prepare("--replay-program")
        self.assertEqual((run.returncode, self.asked()), (1, []))
        self.assertIn("The v0.6.1 browser was published without a replay program", run.stderr)
        self.assertFalse((self.checkout / "build/reb-replay").exists())

    def test_another_program_than_the_pinned_one_leaves_nothing(self):
        for about, damage in {
                "FAILED": lambda: self.pin(replay_sha256="a" * 64),
                "does not record this replay program": lambda: (self.provenance(), self.pin(
                    replay_sha256=package.digest_file(self.archive))),
                "of another browser build": lambda: (self.provenance(build_source_commit="e" * 40), self.pin(
                    replay_sha256=package.digest_file(self.archive))),
                "replay_sha256 \\(a SHA-256, or none\\)": lambda: self.pin(replay_sha256="PLACEHOLDER")}.items():
            for arguments in ([], ["--replay-program"]):
                with self.subTest(about, arguments=arguments):
                    damage()
                    run = self.prepare(*arguments)
                    self.assertEqual(run.returncode, 1, run.stdout)
                    self.assertRegex(run.stdout + run.stderr, about)
                    self.assertFalse((self.checkout / "build/release-pair").exists())
                    self.assertFalse((self.checkout / "build/reb-replay").exists())

    def test_a_source_checkout_gets_the_program_in_one_step(self):
        # Its browser inputs may be newer than the released browser.
        (self.checkout / "browser").mkdir()
        (self.checkout / "browser/newer").write_text("changed\n")
        self.git("add", "browser")
        self.assertEqual(self.prepare("--check-pin").returncode, 1)
        installed = self.checkout / "build/reb-replay"
        for _ in range(2):
            run = self.prepare("--replay-program")
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual(self.asked(), [f"{BRAVE}.provenance.json", REPLAY])
            self.assertEqual(package.check_folder(installed), self.record)
        # One that somebody built and put there is theirs.
        (installed / "reb-replay").write_text("my own")
        run = self.prepare("--replay-program")
        self.assertEqual((run.returncode, self.asked()), (1, []))
        self.assertIn("Refusing to replace build/reb-replay", run.stderr)
        self.assertEqual((installed / "reb-replay").read_text(), "my own")


if __name__ == "__main__":
    unittest.main()
