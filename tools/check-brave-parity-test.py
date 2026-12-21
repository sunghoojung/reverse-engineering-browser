#!/usr/bin/env python3
"""Checks of the parity comparison and the currency report that need no browser and no network."""

import argparse
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import re
import struct
import tempfile
import unittest
from unittest import mock

from brave_parity import collect, compare, facts, server

ROOT = Path(__file__).resolve().parents[1]
KEY = bytes(32)


def collection(**values):
    return {"facts": {name.replace("__", "."): value for name, value in values.items()}}


def side(session=None, components=False, checks=False):
    return {"schema": collect.SCHEMA, "version": "Synthetic 157.1.99.0", "runs": 3, "session": session, "flags": [],
            "components": components, "debug_checks": {"chromium": checks, "v8": checks}, "page": "p", "key_check": "k"}


def currency():
    spec = importlib.util.spec_from_file_location("brave_currency", ROOT / "tools/check-brave-currency.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def client_hello(extensions):
    body = b"\x03\x03" + bytes(32) + b"\x00" + b"\x00\x04\x1a\x1a\x13\x01" + b"\x01\x00"
    packed = b"".join(struct.pack(">HH", kind, len(value)) + value for kind, value in extensions)
    body += struct.pack(">H", len(packed)) + packed
    message = b"\x01" + len(body).to_bytes(3, "big") + body
    return b"\x16\x03\x01" + struct.pack(">H", len(message)) + message


class Parity(unittest.TestCase):
    def test_every_reported_fact_is_listed(self):
        page = "".join((server.PAGE / name).read_text() for name in ("probe.js", "worker.js"))
        named = set(re.findall(r'collect\("([a-z.A-Z]+)"', page)) | set(re.findall(r'^  "(worker\.\w+)":', page, re.M))
        for kind in re.findall(r"collect\(`\$\{kind\}(\.\w+)`", page):
            named |= {"webgl" + kind, "webgl2" + kind}
        named |= {"headers." + kind for kind in re.findall(r"echo\?kind=([a-z-]+)", page)}
        named |= {"headers." + kind for _, _, kind in server.FILES.values() if kind}
        named |= {"headers.acceptLanguage", "tls.clientHello"}
        self.assertEqual(named, set(facts.FACTS))

    def test_machine_values_and_unknown_facts_leave_only_a_digest(self):
        kept = collect.protect({"webgl.identity": ["Synthetic GPU"], "something.new": "private", "ua.string": "public"}, KEY)
        self.assertEqual(kept["ua.string"], "public")
        self.assertNotIn("Synthetic", json.dumps(kept))
        self.assertRegex(kept["something.new"], r"^digest:[0-9a-f]{16}$")

    def test_differences(self):
        a = collection(ua__string=["x"], surface__globals=[["one", "two"]], navigator__plugins=["p", "q"],
                       canvas__pixels=["d1", "d2"], speed__dom=[10, 11, 12], speed__math=[10, 10, 30])
        b = collection(ua__string=["x"], surface__globals=[["one", "three"]], navigator__plugins=["r"],
                       canvas__pixels=["d3", "d4"], speed__dom=[80, 90, 85], speed__math=[20, 21, 22])
        self.assertEqual(dict(compare.differences(a, b)), {
            "surface.globals": ["only in A: two", "only in B: three"],
            "navigator.plugins": ["varies between runs | the same in every run"],
            # Runs that overlap, as speed.math's do, are not a difference.
            "speed.dom": ["11 | 85"],
        })

    def test_a_cause_covers_only_the_browser_it_is_true_of(self):
        known = json.loads(compare.KNOWN.read_text())["differences"]
        for entry in known:
            self.assertIn(entry["kind"], {"launch flag", "js flag", "patch", "profile", "build"})
            self.assertTrue(any(re.fullmatch(entry["fact"], name) for name in facts.FACTS), entry["fact"])

        def kind(name, item, a, b):
            entry = compare.cause(known, name, item, (a, b))
            return entry and entry["kind"]
        official, research = side(), side(session="default", checks=True)
        self.assertIsNone(kind("surface.globals", "only in B: global.reb function/0", official, research))
        self.assertEqual(kind("speed.webAssembly", "6 | 27", official, research), "js flag")
        self.assertEqual(kind("speed.webAssembly", "6 | 27", official, side(session="low", checks=True)), "build")
        self.assertEqual(kind("js.recursionDepth", "14142 | 11264", official, research), "build")
        # The other browser is the slow one, or both were built the same way.
        self.assertIsNone(kind("speed.dom", "90 | 10", official, research))
        self.assertIsNone(kind("js.recursionDepth", "11264 | 14142", official, research))
        self.assertIsNone(kind("speed.dom", "10 | 90", research, research))
        # The next build has the same version and no debug checks, so they explain nothing.
        self.assertIsNone(kind("speed.dom", "10 | 90", official, side(session="default")))

    def test_only_missing_lists_explain_what_shields_loads(self):
        known = json.loads(compare.KNOWN.read_text())["differences"]
        lists, none = side(components=True), side()
        item = "cross-site /script/su.js: blocked | loaded"
        self.assertEqual(compare.cause(known, "shields.blocking", item, (lists, none))["kind"], "profile")
        self.assertIsNone(compare.cause(known, "shields.blocking", item, (lists, lists)))
        self.assertIsNone(compare.cause(known, "shields.blocking", item, (none, none)))
        # The browser without lists is the one that blocks.
        self.assertIsNone(compare.cause(known, "shields.blocking", item, (none, lists)))

    def compare(self, a, b):
        """The exit status and the text of one comparison of two collections."""
        with tempfile.TemporaryDirectory() as directory:
            paths = []
            for index, values in enumerate((a, b)):
                paths.append(Path(directory) / f"{index}.json")
                paths[-1].write_text(json.dumps({**side(), **values}))
            text = io.StringIO()
            with contextlib.redirect_stdout(text):
                status = compare.compare(argparse.Namespace(a=paths[0], b=paths[1], known=compare.KNOWN, limit=8))
            return status, text.getvalue()

    def test_a_comparison_fails_on_what_it_did_not_measure(self):
        whole = {name: [1] for name in facts.FACTS}
        self.assertEqual(self.compare({"facts": whole}, {"facts": whole})[0], 0)
        status, text = self.compare({"facts": {}}, {"facts": {}})
        self.assertEqual(status, 1)
        self.assertIn(" 0 measured in both", text)
        out = {**whole, "canvas.pixels": ["timed out"]}
        status, text = self.compare({"facts": out}, {"facts": out})
        self.assertEqual(status, 1)
        self.assertIn("B: canvas.pixels: timed out in every run", text)
        status, text = self.compare({"facts": {**whole, "speed.dom": [10, 11, 12]}},
                                    {"facts": {**whole, "speed.dom": [100, "timed out", 110]}})
        self.assertEqual(status, 1)
        self.assertIn("B: speed.dom: timed out in 1 of 3 runs", text)
        # Widevine is refused with an error, which is the answer.
        refused = {**whole, "media.widevine": ["threw NotSupportedError: no"]}
        self.assertEqual(self.compare({"facts": refused}, {"facts": refused})[0], 0)

    def test_a_failed_digest_fact_still_reads_as_failed(self):
        kept = collect.protect({"canvas.pixels": "timed out", "webgl.limits": "threw TypeError: private text"}, KEY)
        self.assertEqual(kept, {"canvas.pixels": "timed out", "webgl.limits": "threw TypeError"})
        self.assertEqual(set(compare.unmeasured({"facts": {name: [value] for name, value in kept.items()}})), set(facts.FACTS))

    def test_debug_checks_are_read_from_the_browser_code(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "Contents/MacOS/browser"
            code = Path(directory) / "Contents/Frameworks/Synthetic Framework"
            for path in (binary, code):
                path.parent.mkdir(parents=True)
                path.write_bytes(b"code")
                path.chmod(0o700)
            self.assertEqual(collect.debug_checks(binary), {"chromium": False, "v8": False})
            code.write_bytes(b"..CalledOnValidThread()..")
            self.assertEqual(collect.debug_checks(binary), {"chromium": True, "v8": False})
            code.unlink()
            with self.assertRaises(SystemExit):
                collect.debug_checks(binary)

    def test_client_hello_drops_the_random_parts(self):
        parsed = server.parse_client_hello(client_hello([
            (0x2A2A, b""), (43, b"\x04\x3a\x3a\x03\x04"), (16, b"\x00\x03\x02h2"), (10, b"\x00\x04\x4a\x4a\x00\x1d")]))
        self.assertEqual(parsed, {"legacyVersion": "0x0303", "ciphers": ["0x1301"], "versions": ["0x0304"],
                                  "alpn": ["h2"], "groups": [29], "extensions": [10, 16, 43]})
        with self.assertRaises(ValueError):
            server.parse_client_hello(b"GET / HTTP/1.1\r\n\r\n")


class Currency(unittest.TestCase):
    def replay(self, upstream, *edits):
        module = currency()
        with tempfile.TemporaryDirectory() as directory:
            patches = []
            for index, (before, after) in enumerate(edits):
                patch = Path(directory) / f"000{index}-synthetic.patch"
                patch.write_text(f"--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n one\n-{before}\n+{after}\n three\n")
                patches.append(patch)
            with mock.patch.object(module, "source", return_value=upstream), \
                    mock.patch.object(module, "brave_patch", return_value=lambda path: None):
                return module.replay("chromium", patches, {"brave-core": "v0", "chromium": "0"})

    def test_patches_apply_in_order_on_each_other(self):
        self.assertEqual(self.replay(b"one\ntwo\nthree\n", ("two", "2"), ("2", "II")),
                         (1, [], ["0000-synthetic.patch", "0001-synthetic.patch"]))

    def test_a_conflict_is_named_once_and_holds_the_later_patches(self):
        touched, conflicts, clean = self.replay(b"one\nchanged\nthree\n", ("two", "2"), ("2", "II"))
        self.assertEqual([(name, path) for name, path, _ in conflicts], [("0000-synthetic.patch", "file.txt")])
        self.assertEqual((touched, clean), (1, []))

    def releases(self, *found, latest=None):
        """What the report recognises in these releases, the first being the pin."""
        module = currency()
        found = [{"tag_name": tag, "name": title, "prerelease": False, "draft": False,
                  "assets": [{"name": name} for name in names]} for tag, title, *names in found]
        marked = next((release for release in found if release["tag_name"] == latest), found[-1])
        with mock.patch.object(module, "api", side_effect=lambda path: marked if path.endswith("/latest") else found):
            return [release["tag_name"] for release in module.stable_releases(found[0]["tag_name"])]

    def test_only_a_release_of_a_known_form_is_left_out(self):
        pin = ("v1.0.1", "Release v1.0.1 (Chromium 1)", "Brave-Browser-arm64.dmg")
        self.assertEqual(self.releases(
            pin, ("v1.0.2", "Release v1.0.2 (Chromium 1)", "brave-core-ios-1.0.2.ipa"),
            ("v1.2.0", "Nightly v1.2.0 (Chromium 2)", "Brave-Browser-Nightly-arm64.dmg"),
            ("v1.1.0", "Release v1.1.0 (Chromium 2)", "Brave-Browser-arm64.dmg")), ["v1.0.1", "v1.1.0"])
        self.assertEqual(self.releases(pin), ["v1.0.1"])
        for newer in (("v1.1.0", "Release v1.1.0 (Chromium 2)", "Brave-arm64.dmg"),
                      ("v1.1.0", "Brave v1.1.0", "Brave-Browser-arm64.dmg"),
                      ("v1.1.0", "Release v1.1.0 (Chromium 2)")):
            with self.subTest(newer), self.assertRaises(SystemExit) as stopped:
                self.releases(pin, newer)
            self.assertIn("nothing was compared", str(stopped.exception))
        # A new form of tag is seen through GitHub's own mark for the latest release.
        with self.assertRaises(SystemExit):
            self.releases(pin, ("1.1.0", "Release v1.1.0 (Chromium 2)", "Brave-Browser-arm64.dmg"))

    def test_a_file_that_is_gone_is_said_to_be_gone(self):
        _, conflicts, _ = self.replay(None, ("two", "2"))
        self.assertIn("gone upstream", conflicts[0][2])


if __name__ == "__main__":
    unittest.main()
