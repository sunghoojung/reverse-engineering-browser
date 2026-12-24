#!/usr/bin/env python3
"""Synthetic Brave provenance records; no browser build, download or execution."""

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import replay_package_fixture  # noqa: E402


HELPER = Path(__file__).with_name("write-brave-provenance.py")
PINS = {
    "brave-core": "v1.95.52",
    "chromium": "151.0.7922.108",
    "v8": "20ad8d002c17ccc7ccfbefc6c4dcf1242fe80921",
    "depot_tools": "a20039648c0de69d8156906b18052bd47e9bf230",
}
GENERATED = """# Do not edit, any changes will be lost on next build.
import("//brave/build/args/brave_defaults.gni")
is_component_build=false
target_cpu="arm64"
is_official_build=false
is_debug=false
dcheck_always_on=false
brave_channel="development"
skip_signing=true
enable_updater=false
enable_sparkle=false
brave_services_key=""
"""
ARGS = """# This file is user-editable.
import("//out/Static_arm64/args_generated.gni")
cc_wrapper = "sccache"  # compiler cache
symbol_level = 0
"""
CDHASH = "c" * 40
VERSION = "Brave Browser 151.1.95.0"


def git(root, *arguments):
    environment = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    return subprocess.run(
        ["git", "-c", "user.name=Synthetic", "-c", "user.email=synthetic@example.invalid",
         *arguments], cwd=root, env=environment, check=True, capture_output=True, text=True,
    ).stdout.strip()


class BraveProvenance(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("brave_provenance", HELPER)
        self.helper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.helper)
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "repository"
        config = self.root / "browser/config"
        config.mkdir(parents=True)
        for name, value in PINS.items():
            (config / f"{name}.rev").write_text(value + "\n")
        git(self.root, "init", "--quiet")
        git(self.root, "add", ".")
        git(self.root, "commit", "--quiet", "--no-verify", "-m", "Pins")
        self.commit = git(self.root, "rev-parse", "HEAD")
        self.helper.__file__ = str(self.root / "tools/write-brave-provenance.py")
        self.build = Path(temporary.name) / "src/out/Static_arm64"
        self.build.mkdir(parents=True)
        (self.build / "args_generated.gni").write_text(GENERATED)
        self.args = self.build / "args.gn"
        self.args.write_text(ARGS)
        self.output = Path(temporary.name) / "release"
        self.output.mkdir()
        self.zip = self.output / "Brave-Browser-Development-v0.6.2-macos-arm64.zip"
        self.zip.write_bytes(b"synthetic browser archive")
        self.record = self.output / "Brave-Browser-Development-v0.6.2-macos-arm64.provenance.json"
        self.receipt()

    def argv(self, **overrides):
        values = {
            "zip": str(self.zip), "sha256": self.helper.digest(self.zip),
            "source-commit": self.commit, "build-args": str(self.args),
            "executable-version": VERSION, "cdhash": CDHASH, **overrides,
        }
        return [item for name, value in values.items() for item in (f"--{name}", value)]

    def write(self, **overrides):
        with contextlib.redirect_stdout(io.StringIO()):
            self.helper.main(self.argv(**overrides))

    def receipt(self, **source):
        path = self.root / "build/integrated-brave-complete.json"
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps({"output": {}, "source": {
            "integration": self.commit, "brave": str(self.build.parents[1] / "brave"), "upstream": {}, **source}}))

    def test_carried_build_names_its_origin_and_digests(self):
        chain = [{"integration": letter * 40, "state_sha256": letter * 64, "complete_sha256": "0" * 64}
                 for letter in "ab"]
        self.receipt(carried_from=chain)
        self.write()
        record = json.loads(self.record.read_text())
        self.assertEqual(record["carried_from"], [
            {"build_source_commit": letter * 40, "state_receipt_sha256": letter * 64,
             "completion_receipt_sha256": "0" * 64} for letter in "ab"])
        self.assertIn("Carried forward: a proven copy of the finished build at " + "a" * 40, record["build_origin"])
        self.assertNotIn(str(self.root.parent), self.record.read_text())

    def test_fresh_build_and_missing_receipt_do_not_claim_a_carry(self):
        self.write()
        without, errors = self.record.read_bytes(), io.StringIO()
        (self.root / "build/integrated-brave-complete.json").unlink()
        with contextlib.redirect_stderr(errors):
            self.write()
        self.assertIn("cannot say whether this build was carried forward", errors.getvalue())
        self.assertEqual(self.record.read_bytes(), without)
        self.assertNotIn("carried_from", json.loads(without))

    def test_receipt_of_another_build_is_refused(self):
        entry = {"integration": "a" * 40, "state_sha256": "a" * 64, "complete_sha256": "0" * 64}
        cases = {
            "another build source commit": {"integration": "d" * 40},
            "another Brave checkout": {"brave": str(self.root / "src/brave")},
            "Malformed carry record": {"carried_from": [{**entry, "state_sha256": "/Users/someone/state.json"}]},
            "Malformed completion receipt": {"brave": None},
        }
        for message, source in cases.items():
            self.receipt(**source)
            with self.subTest(message), self.assertRaisesRegex(ValueError, message):
                self.write()
        self.assertFalse(self.record.exists())

    def test_the_replay_program_of_this_build_is_recorded_and_another_refused(self):
        pins = {name.replace("-", "_"): value for name, value in PINS.items()}
        self.write()
        without = json.loads(self.record.read_text())
        self.record.unlink()
        for nth, (about, refused) in enumerate({
                "": None, "it has another build_source_commit": {"build_source_commit": "e" * 40},
                "it has another browser_cdhash": {"browser_cdhash": "e" * 40},
                "it has another pins": {"pins": {**pins, "v8": "e" * 40}}}.items()):
            folder = self.output / str(nth)
            record = replay_package_fixture.write_folder(
                folder / "reb-replay", **{"build_source_commit": self.commit, "pins": pins, **(refused or {})})
            archive = replay_package_fixture.write_archive(folder / "reb-replay", folder)
            with self.subTest(about):
                if refused:
                    with self.assertRaisesRegex(ValueError, about):
                        self.write(replay=str(archive), output=str(folder / "record.json"))
                    self.assertFalse((folder / "record.json").exists())
                else:
                    self.write(replay=str(archive))
                    self.assertEqual(json.loads(self.record.read_text()), {
                        **without, "replay_program": replay_package_fixture.provenance_entry(archive, record)})

    def test_record_is_deterministic_and_complete(self):
        self.write()
        first = self.record.read_bytes()
        self.write(output=str(self.output / "again.json"))
        self.assertEqual(first, (self.output / "again.json").read_bytes())
        record = json.loads(first)
        self.assertEqual(record["schema"], "reb-brave-distribution-provenance-v1")
        self.assertEqual(record["release"], "v0.6.2")
        self.assertEqual(record["artifact"], self.zip.name)
        self.assertEqual(record["sha256"], self.helper.digest(self.zip))
        self.assertEqual(record["size_bytes"], self.zip.stat().st_size)
        self.assertEqual(record["browser_version"], "151.1.95.0")
        self.assertEqual(record["app_cdhash"], CDHASH)
        self.assertEqual(record["build_source_commit"], self.commit)
        self.assertEqual(record["pins"], {
            "brave_core": PINS["brave-core"], "chromium": PINS["chromium"],
            "v8": PINS["v8"], "depot_tools": PINS["depot_tools"],
        })
        self.assertEqual(record["build_args"]["target_cpu"], "arm64")
        self.assertIs(record["build_args"]["is_component_build"], False)
        self.assertEqual(record["build_args"]["symbol_level"], 0)
        self.assertEqual(record["build_args"]["cc_wrapper"], "sccache")
        self.assertEqual(record["build_args"]["brave_services_key"], "")
        self.assertEqual(record["build_args_imports"], ["//brave/build/args/brave_defaults.gni"])
        self.assertEqual(list(record["build_args"]), sorted(record["build_args"]))

    def test_pins_come_from_the_build_commit_not_the_worktree(self):
        (self.root / "browser/config/brave-core.rev").write_text("v1.96.1\n")
        self.write()
        self.assertEqual(json.loads(self.record.read_text())["pins"]["brave_core"], "v1.95.52")

    def test_later_assignment_wins_and_credentials_and_paths_are_redacted(self):
        self.args.write_text(ARGS + 'symbol_level = 1\ngoogle_api_key = "synthetic"\n'
                             'mac_sdk_path = "/Users/someone/sdk"\n')
        self.write()
        args = json.loads(self.record.read_text())["build_args"]
        self.assertEqual(args["symbol_level"], 1)
        self.assertEqual(args["google_api_key"], "<redacted: credential>")
        self.assertEqual(args["mac_sdk_path"], "<redacted: local path>")
        self.assertNotIn("synthetic", self.record.read_text())

    def test_rerun_accepts_only_the_identical_record(self):
        self.write()
        first = self.record.read_bytes()
        self.write()
        self.assertEqual(self.record.read_bytes(), first)
        with self.assertRaises(FileExistsError):
            self.write(cdhash="b" * 40)
        self.assertEqual(self.record.read_bytes(), first)

    def test_existing_record_is_not_replaced(self):
        self.record.write_text("existing")
        with self.assertRaises(FileExistsError):
            self.write()
        self.assertEqual(self.record.read_text(), "existing")

    def test_inconsistent_inputs_are_rejected_without_output(self):
        cases = {
            "changed archive hash": {"sha256": "0" * 64},
            "short commit": {"source-commit": self.commit[:12]},
            "unknown commit": {"source-commit": "d" * 40},
            "uppercase CDHash": {"cdhash": CDHASH.upper()},
            "other Chromium major": {"executable-version": "Brave Browser 150.1.95.0"},
            "other Brave minor": {"executable-version": "Brave Browser 151.1.96.0"},
            "no version": {"executable-version": "Brave Browser"},
        }
        for name, overrides in cases.items():
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.write(**overrides)
        renamed = self.output / "Brave-Browser-Development-0.6.2-macos-arm64.zip"
        renamed.write_bytes(self.zip.read_bytes())
        with self.assertRaises(ValueError):
            self.write(zip=str(renamed))
        self.assertEqual(sorted(path.name for path in self.output.iterdir()),
                         sorted([self.zip.name, renamed.name]))

    def test_build_arguments_must_describe_a_research_distribution(self):
        cases = {
            "component build": GENERATED.replace("is_component_build=false", "is_component_build=true"),
            "missing updater flag": GENERATED.replace("enable_updater=false\n", ""),
            "bundled service": GENERATED + "enable_brave_wallet=true\n",
            "service opt-in": GENERATED + "reb_enable_bundled_brave_services=true\n",
            "conditional": GENERATED + "if (is_mac) {\n  symbol_level = 1\n}\n",
            "escaping import": GENERATED + 'import("//out/../secrets.gni")\n',
        }
        for name, generated in cases.items():
            with self.subTest(name=name), self.assertRaises(ValueError):
                (self.build / "args_generated.gni").write_text(generated)
                self.write()
        self.assertFalse(self.record.exists())


if __name__ == "__main__":
    unittest.main()
