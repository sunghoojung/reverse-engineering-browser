#!/usr/bin/env python3
"""Checks of the parity comparison and the currency report that need no browser and no network."""

import importlib.util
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

    def test_a_cause_covers_only_the_lines_it_names(self):
        known = json.loads(compare.KNOWN.read_text())["differences"]
        for entry in known:
            self.assertIn(entry["kind"], {"launch flag", "js flag", "patch", "profile", "build"})
            self.assertTrue(any(re.fullmatch(entry["fact"], name) for name in facts.FACTS), entry["fact"])
        research = {"version": "Brave Browser Development 157.1.99.0", "session": "default"}
        official = {"version": "Brave Browser 157.1.99.57", "session": None}
        self.assertIsNone(compare.cause(known, "surface.globals", "only in B: global.reb function/0", (official, research)))
        self.assertEqual(compare.cause(known, "speed.webAssembly", "6 | 27", (official, research))["kind"], "js flag")
        low = compare.cause(known, "speed.webAssembly", "6 | 27", (official, {**research, "session": "low"}))
        self.assertEqual(low["kind"], "build")
        self.assertIsNone(compare.cause(known, "speed.dom", "10 | 90", (official, official)))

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

    def test_a_file_that_is_gone_is_said_to_be_gone(self):
        _, conflicts, _ = self.replay(None, ("two", "2"))
        self.assertIn("gone upstream", conflicts[0][2])


if __name__ == "__main__":
    unittest.main()
