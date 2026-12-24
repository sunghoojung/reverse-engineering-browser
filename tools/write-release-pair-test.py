#!/usr/bin/env python3
"""Synthetic release receipts; no browser download or execution."""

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
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import replay_package  # noqa: E402
import replay_package_fixture  # noqa: E402


HELPER = Path(__file__).with_name("write-release-pair.py")
REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
TAG = "v0.6.2"
# An unchanged earlier build keeps that release's name; v0.6.1 stands in for one.
BRAVE_TAG = "v0.6.1"
NAME = f"Brave-Browser-Development-{BRAVE_TAG}-macos-arm64"
CDHASH = "c" * 40
BUILD = "b" * 40
SOURCE_URL = "https://github.com/sunghoojung/reverse-engineering-browser/releases/download/brave-0.6.1-bd3cd7e"


def pin_script(**values):
    lines = "".join(f"readonly {name}={value}\n" for name, value in values.items())
    return (
        "#!/usr/bin/env bash\n# BEGIN reviewed paired browser pin\n# Reviewed values.\n"
        f"{lines}# END reviewed paired browser pin\n"
    )


class ReleasePair(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("release_pair", HELPER)
        self.helper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.helper)
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.helper.__file__ = str(self.root / "tools/write-release-pair.py")
        self.output = self.root / "build/release-pair"
        self.output.mkdir(parents=True)
        self.info = {
            "CFBundleShortVersionString": "0.6.2",
            "OriginTraceReleaseType": "paired",
        }
        self.plist = self.root / "apps/research-ui/macos/Info.plist"
        self.plist.parent.mkdir(parents=True)
        self.plist.write_bytes(plistlib.dumps(self.info))
        self.write_app()
        (self.output / "source").mkdir()
        self.brave = self.output / "source" / f"{NAME}.zip"
        self.brave.write_bytes(b"synthetic paired browser")
        self.provenance = self.output / "source" / f"{NAME}.provenance.json"
        self.browser = {
            "schema": "reb-brave-distribution-provenance-v1", "release": BRAVE_TAG,
            "artifact": f"{NAME}.zip", "sha256": self.helper.digest(self.brave),
            "build_source_commit": BUILD, "app_cdhash": CDHASH,
            "pins": replay_package_fixture.PINS,
        }
        self.pin = {}
        self.write_provenance(self.browser)
        self.environment = {
            "GITHUB_REF_TYPE": "tag", "GITHUB_REF_NAME": TAG, "GITHUB_RUN_ID": "123",
            "RELEASE_TAG": TAG,
        }

    def write_app(self, program=None):
        """An application's ZIP as ditto writes it, with this folder as its replay program."""
        with zipfile.ZipFile(self.output / f"Origin-Trace-{TAG}-macos.zip", "w") as archive:
            archive.writestr("Origin Trace.app/Contents/MacOS/OriginTrace", b"synthetic app")
            archive.writestr("__MACOSX/Origin Trace.app/Contents/MacOS/._OriginTrace", b"")
            if program:
                archive.writestr(f"{replay_package.APP_RESOURCES}/", b"")
                for path in sorted(program.iterdir()):
                    archive.write(path, f"{replay_package.APP_RESOURCES}/{path.name}")

    def write_replay(self, **about):
        """A browser that was published with a replay program, and an application with it."""
        self.replay = self.root / "reb-replay"
        shutil.rmtree(self.replay, ignore_errors=True)
        record = replay_package_fixture.write_folder(self.replay, **{"release": BRAVE_TAG, **about})
        archive = self.output / "source" / f"reb-replay-{BRAVE_TAG}-macos-arm64.zip"
        archive.unlink(missing_ok=True)
        replay_package.write_archive(self.replay, archive)
        self.write_app(self.replay)
        self.write_provenance({**self.browser, "replay_program": replay_package_fixture.provenance_entry(archive, record)})
        self.write_pin(replay_sha256=self.helper.digest(archive))
        return archive

    def write_pin(self, **overrides):
        self.pin = {
            "brave_name": NAME, "source_url": SOURCE_URL,
            "brave_sha256": self.helper.digest(self.brave),
            "provenance_sha256": self.helper.digest(self.provenance),
            "replay_sha256": "none", "build_source": BUILD, **overrides,
        }
        script = self.root / self.helper.PIN_SCRIPT
        script.parent.mkdir(parents=True, exist_ok=True)
        script.write_text(pin_script(**self.pin))

    def write_provenance(self, browser):
        self.provenance.write_text(json.dumps(browser))
        self.write_pin()

    def run_helper(self):
        with patch.dict(os.environ, self.environment, clear=True), patch.object(
            self.helper.subprocess, "check_output", return_value="a" * 40 + "\n"
        ):
            self.helper.main()

    def test_pair_records_browser_provenance_notes_and_checksums(self):
        self.run_helper()
        pair = json.loads((self.output / f"Origin-Trace-Brave-{TAG}.provenance.json").read_text())
        self.assertEqual(pair["schema"], "origin-trace-release-pair-v2")
        self.assertEqual(pair["source_commit"], "a" * 40)
        self.assertEqual(pair["brave"]["provenance"], self.browser)
        self.assertEqual(pair["brave"]["sha256"], self.helper.digest(self.brave))
        self.assertEqual(pair["brave"]["cdhash"], CDHASH)
        self.assertEqual(pair["brave"]["build_source_commit"], BUILD)
        self.assertEqual(pair["brave"]["hosted_source"], f"{SOURCE_URL}/{NAME}.zip")
        self.assertEqual((self.output / f"{NAME}.zip").read_bytes(), self.brave.read_bytes())
        sums = (self.output / f"SHA256SUMS-{TAG}.txt").read_text().splitlines()
        self.assertEqual([line.split("  ")[1] for line in sums], [
            f"Origin-Trace-{TAG}-macos.zip", f"{NAME}.zip", f"{NAME}.provenance.json",
            f"Origin-Trace-Brave-{TAG}.provenance.json",
        ])
        for line in sums:
            checksum, name = line.split("  ")
            self.assertEqual(checksum, self.helper.digest(self.output / name))
        notes = (self.output / "release-notes.md").read_text()
        downloads = f"{self.helper.REPOSITORY}/releases/download/{TAG}"
        for phrase in [f"{downloads}/{NAME}.zip", f"{downloads}/{NAME}.provenance.json",
                       f"{downloads}/SHA256SUMS-{TAG}.txt", CDHASH, "a" * 40,
                       "Brave v1.99.57 and Chromium 157.0.8103.79", "not an official Brave release",
                       "not Apple-notarized", "consumer services", "dormant", "## Changes since v0.6.1",
                       "first published with v0.6.1", "Light recording and replay", "byte for byte",
                       "Before v0.6.1 was published", "REB_NATIVE_WASM_CALL_INDIRECT",
                       "defines every native V8 flag", "`REB_NATIVE_QUIET_MODE=0`"]:
            self.assertIn(phrase, notes)
        self.assertNotIn("\u2014", notes)
        self.assertNotIn("a new Brave Browser Development build", notes)
        self.assertNotIn("Checked live on this build", notes)
        pair = json.loads((self.output / f"Origin-Trace-Brave-{TAG}.provenance.json").read_text())
        self.assertIn("Guest-state adapters, JavaScript dispatch sites and Finder automatic launch "
                      "were not exercised live", pair["pairing"]["limits"])

        self.assertNotIn("replay_program", pair)
        self.assertIn("`reb-replay`, a program built from the source", notes)

    def test_pair_records_the_replay_program_the_application_carries(self):
        archive = self.write_replay()
        self.run_helper()
        pair = json.loads((self.output / f"Origin-Trace-Brave-{TAG}.provenance.json").read_text())
        self.assertEqual(pair["replay_program"], {
            "artifact": archive.name, "sha256": self.helper.digest(archive), "size_bytes": archive.stat().st_size,
            "hosted_source": f"{SOURCE_URL}/{archive.name}",
            "installed_in": "Origin Trace.app/Contents/Resources/reb-replay", "v8_sources": "a19ba7a2"})
        self.assertEqual(pair["brave"]["provenance"]["replay_program"]["record"]["build_source_commit"], BUILD)
        # The release's own files stay the same: the program is in the application.
        sums = (self.output / f"SHA256SUMS-{TAG}.txt").read_text()
        self.assertEqual((len(sums.splitlines()), "reb-replay" in sums), (4, False))
        notes = (self.output / "release-notes.md").read_text()
        self.assertIn("Origin Trace carries the one of this browser build", notes)
        self.assertNotIn("This release has none in the app", notes)

    def test_a_replay_program_that_is_not_the_browsers_is_refused(self):
        def stripped_provenance():
            self.write_replay()
            self.write_provenance(self.browser)
            self.write_pin(replay_sha256="a" * 64)

        def unpinned():
            self.write_replay()
            self.write_pin()

        def only_in_the_app():
            self.write_replay()
            self.write_provenance(self.browser)

        def not_in_the_app():
            self.write_replay()
            self.write_app()

        def another_in_the_app():
            self.write_replay()
            another = self.root / "another/reb-replay"
            shutil.rmtree(another.parent, ignore_errors=True)
            replay_package_fixture.write_folder(another, release=BRAVE_TAG, sources="2b2b2b2b")
            self.write_app(another)

        def damaged_in_the_app():
            self.write_replay()
            (self.replay / "icudtl.dat").write_bytes(b"other data")
            self.write_app(self.replay)

        def file_missing_in_the_app():
            self.write_replay()
            (self.replay / "window.json").unlink()
            self.write_app(self.replay)

        def changed_bytes():
            archive = self.write_replay()
            archive.write_bytes(archive.read_bytes() + b"x")

        def another_pinned():
            self.write_replay()
            self.write_pin(replay_sha256="a" * 64)

        cases = {
            "The pin names a replay program, and Brave provenance does not": stripped_provenance,
            "Brave provenance names a replay program, and the pin names none": unpinned,
            "The application carries a replay program, and the pin names none": only_in_the_app,
            "The application does not carry the pinned replay program": not_in_the_app,
            "The application does not carry the pinned replay program ": another_in_the_app,
            "icudtl.dat is not the file": damaged_in_the_app,
            "it lacks window.json": file_missing_in_the_app,
            "Pinned replay program bytes changed": changed_bytes,
            "Brave provenance names another replay program than the pin": another_pinned,
            "it has another build_source_commit": lambda: self.write_replay(build_source_commit="e" * 40),
            "it has another browser_cdhash": lambda: self.write_replay(browser_cdhash="e" * 40),
        }
        for about, damage in cases.items():
            with self.subTest(damage=about):
                damage()
                with self.assertRaisesRegex(ValueError, about.strip()):
                    self.run_helper()
                self.assertFalse((self.output / f"{NAME}.zip").exists())

    def rebuild_for_this_release(self, pins=None):
        """Name the browser for TAG, as a build made for this release is."""
        name = f"Brave-Browser-Development-{TAG}-macos-arm64"
        self.brave = self.brave.rename(self.brave.with_name(f"{name}.zip"))
        self.provenance.unlink()
        self.provenance = self.provenance.with_name(f"{name}.provenance.json")
        browser = {**self.browser, "release": TAG, "artifact": f"{name}.zip"}
        if pins is not None:
            browser["pins"] = pins
        self.write_provenance(browser)
        self.write_pin(brave_name=name)
        return name

    def test_browser_built_for_this_release_is_described_as_new(self):
        name = self.rebuild_for_this_release()
        claims = self.helper.PENDING_LIVE or self.helper.ACCEPTED_LIVE
        accepted = claims[:2]
        with patch.object(self.helper, "PENDING_LIVE", ()), patch.object(
                self.helper, "ACCEPTED_LIVE", accepted):
            self.run_helper()
        notes = (self.output / "release-notes.md").read_text()
        self.assertIn("a new Brave Browser Development build", notes)
        # The same pins as the previous release: a rebuild, not an upgrade.
        self.assertIn("a new build of Brave v1.99.57 on Chromium 157.0.8103.79, the same pins "
                      "as v0.6.1", notes)
        self.assertNotIn("up from", notes)
        self.assertIn("## Checked live on this build", notes)
        for claim in accepted:
            self.assertIn(f"- {claim}\n", notes)
        self.assertNotIn(claims[2], notes)
        self.assertNotIn("byte for byte", notes)
        self.assertNotIn("\u2014", notes)
        self.assertTrue((self.output / f"{name}.zip").exists())
        pair = json.loads((self.output / f"Origin-Trace-Brave-{TAG}.provenance.json").read_text())
        self.assertIn("Finder automatic launch was not exercised live", pair["pairing"]["limits"])
        self.assertFalse(any("Guest-state" in limit for limit in pair["pairing"]["limits"]))

    def test_browser_built_from_new_pins_names_the_previous_browser(self):
        self.rebuild_for_this_release({"brave_core": "v1.101.12", "chromium": "159.0.8240.31"})
        with patch.object(self.helper, "PENDING_LIVE", ()), patch.object(
                self.helper, "ACCEPTED_LIVE", ()):
            self.run_helper()
        notes = (self.output / "release-notes.md").read_text()
        self.assertIn("Brave v1.101.12 on Chromium 159.0.8240.31, up from Brave v1.99.57 on "
                      "Chromium 157.0.8103.79", notes)
        self.assertNotIn("the same pins", notes)
        self.assertIn("pinned Brave v1.101.12 and Chromium 159.0.8240.31", notes)

    def test_new_browser_with_claims_pending_live_acceptance_is_refused(self):
        name = self.rebuild_for_this_release()
        with patch.object(self.helper, "PENDING_LIVE", ("A claim not yet run live.",)), \
                self.assertRaisesRegex(ValueError, "pending live acceptance"):
            self.run_helper()
        self.assertFalse((self.output / f"{name}.zip").exists())
        self.assertFalse((self.output / "release-notes.md").exists())

    def test_new_browser_with_no_accepted_claim_says_so(self):
        self.rebuild_for_this_release()
        with patch.object(self.helper, "PENDING_LIVE", ()), patch.object(
                self.helper, "ACCEPTED_LIVE", ()):
            self.run_helper()
        notes = (self.output / "release-notes.md").read_text()
        self.assertIn("No browser capture beyond startup is claimed", notes)

    def test_browser_built_for_a_later_release_is_rejected(self):
        name = "Brave-Browser-Development-v0.6.3-macos-arm64"
        self.brave = self.brave.rename(self.brave.with_name(f"{name}.zip"))
        self.provenance.unlink()
        self.provenance = self.provenance.with_name(f"{name}.provenance.json")
        self.write_provenance({**self.browser, "release": "v0.6.3", "artifact": f"{name}.zip"})
        self.write_pin(brave_name=name)
        with self.assertRaises(ValueError):
            self.run_helper()
        self.assertFalse((self.output / f"{name}.zip").exists())

    def test_changed_browser_or_provenance_bytes_are_rejected(self):
        for path in (self.brave, self.provenance):
            with self.subTest(path=path.name):
                original = path.read_bytes()
                path.write_bytes(original + b" ")
                with self.assertRaises(ValueError):
                    self.run_helper()
                path.write_bytes(original)

    def test_provenance_for_another_archive_or_build_is_rejected(self):
        # prepare-release-brave.sh compares the recorded CDHash with the extracted app.
        for key, value in [("schema", "other"), ("release", "v0.3.0"), ("release", TAG),
                           ("sha256", "0" * 64),
                           ("artifact", "other.zip"), ("build_source_commit", "d" * 40)]:
            with self.subTest(key=key):
                self.write_provenance({**self.browser, key: value})
                with self.assertRaises(ValueError):
                    self.run_helper()

    def test_unfinished_or_mismatched_pin_is_rejected(self):
        for key, value in [("source_url", "PLACEHOLDER"), ("brave_sha256", "PLACEHOLDER"),
                           ("provenance_sha256", "PLACEHOLDER"), ("build_source", "PLACEHOLDER"),
                           ("source_url", "https://example.invalid/releases/download/x"),
                           ("brave_name", "Brave-Browser-Development-v0.6.3-macos-arm64")]:
            with self.subTest(key=key, value=value):
                self.write_pin(**{key: value})
                with self.assertRaises(ValueError):
                    self.run_helper()
        self.assertFalse((self.output / f"{NAME}.zip").exists())

    def test_application_must_be_a_paired_release(self):
        self.plist.write_bytes(plistlib.dumps({**self.info, "OriginTraceReleaseType": "companion"}))
        with self.assertRaises(ValueError):
            self.run_helper()

    def test_provenance_must_record_the_app_cdhash(self):
        for value in [None, "PLACEHOLDER", CDHASH.upper()]:
            with self.subTest(value=value):
                browser = {key: item for key, item in self.browser.items() if key != "app_cdhash"}
                if value is not None:
                    browser["app_cdhash"] = value
                self.write_provenance(browser)
                with self.assertRaises(ValueError):
                    self.run_helper()
        self.assertFalse((self.output / f"{NAME}.zip").exists())

    def test_tag_version_mismatch_is_rejected(self):
        self.environment["GITHUB_REF_NAME"] = "v0.3.2"
        with self.assertRaises(ValueError):
            self.run_helper()

    def test_missing_requested_release_is_rejected(self):
        del self.environment["RELEASE_TAG"]
        with self.assertRaises(ValueError):
            self.run_helper()
        self.assertFalse((self.output / f"{NAME}.zip").exists())

    def test_rerun_reuses_identical_pinned_copies(self):
        self.run_helper()
        recorded = {path.name: path.read_bytes() for path in self.output.iterdir() if path.is_file()}
        self.run_helper()
        self.assertEqual({path.name: path.read_bytes() for path in self.output.iterdir() if path.is_file()},
                         recorded)

    def test_existing_archive_or_provenance_is_not_replaced(self):
        for name in (f"{NAME}.zip", f"{NAME}.provenance.json"):
            with self.subTest(name=name):
                existing = self.output / name
                existing.write_bytes(b"existing")
                with self.assertRaises(FileExistsError):
                    self.run_helper()
                self.assertEqual(existing.read_bytes(), b"existing")
                existing.unlink()

    def test_pin_block_rejects_unexpected_lines(self):
        for block in ["readonly brave_name=$(curl x)\n", "brave_name=x\n", "readonly extra=x\n",
                      "readonly brave_name=a\nreadonly brave_name=b\n"]:
            with self.subTest(block=block), self.assertRaises(ValueError):
                self.helper.pin_block("# BEGIN reviewed paired browser pin\n" + block
                                      + "# END reviewed paired browser pin\n")


class RepositoryPin(unittest.TestCase):
    """The checked-in pin and application agree, and an unfinished pin never passes."""

    def setUp(self):
        spec = importlib.util.spec_from_file_location("release_pair", HELPER)
        self.helper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.helper)
        self.script = (REPOSITORY_ROOT / self.helper.PIN_SCRIPT).read_text()
        with (REPOSITORY_ROOT / "apps/research-ui/macos/Info.plist").open("rb") as source:
            self.info = plistlib.load(source)

    def test_checked_in_pin_names_this_or_an_earlier_release(self):
        pin = self.helper.pin_block(self.script)
        version = "v" + self.info["CFBundleShortVersionString"]
        brave = re.fullmatch(self.helper.PIN_SHAPES["brave_name"], pin["brave_name"]).group(1)
        self.assertLessEqual(self.helper.version_key(brave), self.helper.version_key(version))
        publish = importlib.util.spec_from_file_location(
            "publish_pair", HELPER.with_name("publish-release-pair.py"))
        reviewed = importlib.util.module_from_spec(publish)
        publish.loader.exec_module(reviewed)
        self.assertEqual((reviewed.REVIEWED_TAG, reviewed.REVIEWED_BRAVE_TAG), (version, brave))
        self.assertEqual(self.info["OriginTraceReleaseType"], "paired")
        self.assertLess(self.helper.version_key(self.helper.PREVIOUS_RELEASE),
                        self.helper.version_key(version))

    def test_checked_in_claims_are_notes_lines(self):
        """Each claim becomes one notes line, as is, once it is accepted."""
        claims = [*self.helper.PENDING_LIVE, *self.helper.ACCEPTED_LIVE]
        self.assertEqual(len(claims), len(set(claims)))
        for claim in claims:
            with self.subTest(claim=claim[:40]):
                self.assertIsInstance(claim, str)
                self.assertTrue(claim.endswith("."))
                self.assertNotIn("\n", claim)
                self.assertNotIn("\u2014", claim)
                self.assertEqual(claim.count("`") % 2, 0)

    def test_shell_refuses_placeholders_before_any_work(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "scripts").mkdir()
            (root / "apps/research-ui/macos").mkdir(parents=True)
            (root / "apps/research-ui/macos/Info.plist").write_bytes(plistlib.dumps(self.info))
            block = re.compile(r"# BEGIN reviewed paired browser pin\n.*# END reviewed paired browser pin\n",
                               re.DOTALL)
            placeholders = pin_script(
                brave_name=self.helper.pin_block(self.script)["brave_name"], source_url="PLACEHOLDER",
                brave_sha256="PLACEHOLDER", provenance_sha256="PLACEHOLDER", replay_sha256="PLACEHOLDER",
                build_source="PLACEHOLDER",
            ).split("\n", 1)[1]
            script = root / "scripts/prepare-release-brave.sh"
            script.write_text(block.sub(lambda _: placeholders, self.script, count=1))
            result = subprocess.run(["bash", str(script)], cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            for name in ["source_url", "brave_sha256", "provenance_sha256", "replay_sha256", "build_source"]:
                self.assertIn(name, result.stderr)
            self.assertNotIn("brave_name", result.stderr)
            self.assertFalse((root / "build").exists())
            later = pin_script(
                brave_name="Brave-Browser-Development-v99.0.0-macos-arm64", source_url="PLACEHOLDER",
                brave_sha256="PLACEHOLDER", provenance_sha256="PLACEHOLDER", replay_sha256="PLACEHOLDER",
                build_source="PLACEHOLDER",
            ).split("\n", 1)[1]
            script.write_text(block.sub(lambda _: later, self.script, count=1))
            result = subprocess.run(["bash", str(script)], cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("brave_name", result.stderr)
            self.assertFalse((root / "build").exists())

    def test_only_what_the_brave_build_reads_ends_the_pair(self):
        """A change to an input the Brave build reads refuses the pin; any other change keeps it."""
        inputs = [
            "browser/config/brave-core.rev", "browser/config/chromium.rev",
            "browser/integration/brave/overlay/components/reverse_engineering_browser/BUILD.gn",
            "browser/integration/brave/patches/0001-example.patch",
            "scripts/bootstrap-brave.sh", "scripts/brave-toolchain.sh", "scripts/build-brave-distribution.sh",
            "scripts/build-integrated-brave.sh", "scripts/package-brave-distribution.sh",
            "scripts/sync-browser-integration.sh", "tools/brave_carry.py", "tools/brave_patch_advance.py",
            "tools/brave_patch_contract.py", "tools/check-integrated-brave-state.py",
        ]
        others = [
            "include/reb/event.h", "src/capture/event.cpp", "protocol/native-network-v3.md",
            "services/event-broker/main.cpp", "apps/research-ui/app.js", "tools/check-brave-services.py",
        ]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def git(*arguments):
                return subprocess.run(["git", "-C", str(root), *arguments], check=True,
                                      capture_output=True, text=True).stdout.strip()

            git("init", "-q")
            git("config", "user.email", "release@example.invalid")
            git("config", "user.name", "Release test")
            (root / "apps/research-ui/macos").mkdir(parents=True)
            (root / "apps/research-ui/macos/Info.plist").write_bytes(plistlib.dumps(self.info))
            for path in inputs + others:
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text("built\n")
            git("add", "-A")
            git("commit", "-q", "-m", "Browser build source")
            build = git("rev-parse", "HEAD")
            block = re.compile(r"# BEGIN reviewed paired browser pin\n.*# END reviewed paired browser pin\n",
                               re.DOTALL)
            reviewed = pin_script(
                brave_name=self.helper.pin_block(self.script)["brave_name"],
                source_url="https://github.com/sunghoojung/reverse-engineering-browser/releases/download/brave-test",
                brave_sha256="a" * 64, provenance_sha256="b" * 64, replay_sha256="none",
                build_source=build,
            ).split("\n", 1)[1]
            script = root / "scripts/prepare-release-brave.sh"
            script.write_text(block.sub(lambda _: reviewed, self.script, count=1))
            git("add", "-A")
            git("commit", "-q", "-m", "Pin the browser")

            def check():
                return subprocess.run(["bash", str(script), "--check-pin"], cwd=root, capture_output=True, text=True)

            result = check()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("matches this source's browser inputs", result.stdout)
            for path in others:
                with self.subTest(kept=path):
                    (root / path).write_text("changed\n")
                    git("commit", "-q", "-am", f"Change {path}")
                    result = check()
                    self.assertEqual(result.returncode, 0, result.stderr)
            for path in inputs:
                with self.subTest(refused=path):
                    (root / path).write_text("changed\n")
                    result = check()
                    self.assertEqual(result.returncode, 1, result.stdout)
                    self.assertIn("Browser inputs changed since", result.stderr)
                    git("checkout", "-q", "--", path)
            self.assertFalse((root / "build").exists())

    def test_inputs_name_every_helper_the_build_scripts_import(self):
        """A project helper a listed script runs or a listed helper imports is itself listed."""
        listed = re.search(r"readonly browser_inputs=\(\n(.*?)\n\)", self.script, re.DOTALL).group(1).split()
        pending = [path for path in listed if path.endswith((".sh", ".py"))]
        seen = set()
        while pending:
            path = pending.pop()
            if path in seen:
                continue
            seen.add(path)
            text = (REPOSITORY_ROOT / path).read_text()
            helpers = {f"tools/{name}.py" for name in re.findall(r"^(?:from|import) (\w+)", text, re.MULTILINE)}
            helpers |= set(re.findall(r"tools/[\w-]+\.py", text))
            for helper in sorted(helper for helper in helpers if (REPOSITORY_ROOT / helper).is_file()):
                # Checks the build runs verify its result and never change the browser bytes.
                if helper == "tools/check-brave-services.py":
                    continue
                with self.subTest(script=path, helper=helper):
                    self.assertIn(helper, listed)
                pending.append(helper)


if __name__ == "__main__":
    unittest.main()
