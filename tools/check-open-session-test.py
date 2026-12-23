#!/usr/bin/env python3
"""A finished session opens again with one command, and every tool that refuses one names it. The backend is a stand-in."""

from __future__ import annotations

import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

from vmre_kit import opened

TOOLS = Path(__file__).resolve().parent

# As the real one: it locks the endpoint file while it runs, and takes the file away when it is asked to end.
BACKEND = f"""#!{sys.executable}
import fcntl, json, os, signal, sys, time
from pathlib import Path
Path(__file__).with_name("arguments").write_text(json.dumps(sys.argv[1:]))
path = Path(sys.argv[sys.argv.index("--endpoint-file") + 1])
time.sleep(0.3)
file = open(path, "w")
fcntl.flock(file, fcntl.LOCK_EX)
print("http://127.0.0.1:9", file=file, flush=True)
def end(*_):
    path.unlink()
    os._exit(0)
signal.signal(signal.SIGTERM, end)
while True:
    signal.pause()
"""


class Opened(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.session, self.backend = self.root / "a session", self.root / "backend"
        self.session.mkdir()
        (self.session / opened.EVENTS).write_text("")
        self.backend.write_text(BACKEND)
        self.backend.chmod(0o755)

    def run_tool(self, tool: str, *arguments: object, **more) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, str(TOOLS / tool), *map(str, arguments)], text=True, capture_output=True,
                              timeout=60, check=False, **more)

    def start(self) -> subprocess.Popen:
        process = subprocess.Popen([sys.executable, str(TOOLS / "open-session.py"), str(self.session),
                                    "--backend", str(self.backend)], stdout=subprocess.PIPE, text=True)
        self.addCleanup(process.stdout.close)
        self.addCleanup(process.wait)
        self.addCleanup(process.terminate)
        return process

    def test_it_is_open_until_it_is_told_to_end(self):
        for number in (signal.SIGTERM, signal.SIGINT):
            process = self.start()
            self.assertEqual(process.stdout.readline(), f"endpoint file: {self.session}/research-ui.endpoint\n")
            self.assertTrue(opened.is_open(self.session / opened.ENDPOINT))
            process.send_signal(number)
            self.assertEqual(process.wait(20), 0)
            self.assertFalse((self.session / opened.ENDPOINT).exists())

    def test_a_second_one_is_refused_before_the_first_has_its_file(self):
        first = self.start()
        while not (self.root / "arguments").exists():
            time.sleep(0.01)
        second = self.run_tool("open-session.py", self.session, "--backend", self.backend)
        self.assertEqual((second.returncode, "is open already" in second.stderr), (2, True), second.stderr)
        self.assertIn(opened.ENDPOINT, first.stdout.readline())
        self.assertTrue(opened.is_open(self.session / opened.ENDPOINT))

    def test_the_file_of_a_session_that_was_killed_does_not_stand_in_the_way(self):
        (self.session / opened.ENDPOINT).write_text("http://127.0.0.1:9\n")
        self.assertIn(opened.ENDPOINT, self.start().stdout.readline())

    def test_a_recording_is_opened_with_what_the_backend_asks_for(self):
        def arguments() -> list[str]:
            return opened._command(self.session, self.backend, self.session / opened.ENDPOINT, self.root)
        self.assertNotIn("--socket", arguments())
        (self.session / "recording").mkdir()
        for flag in ("--socket", "--session-request-content", "--session-complete-recording"):
            self.assertIn(flag, arguments())
        (self.session / "capture-configuration-v1.json").write_text(json.dumps({"light_recording": True}))
        self.assertIn("--session-light-recording", arguments())
        self.assertNotIn("--session-complete-recording", arguments())

    def test_a_refusal_of_a_finished_session_says_how_to_open_it(self):
        path = self.session / opened.ENDPOINT
        refused = self.run_tool("vmre.py", "scan", "--endpoint-file", path)
        self.assertEqual(refused.returncode, 2)
        self.assertIn(f"has ended, so it has no endpoint file: open it with `python3 tools/open-session.py '{self.session}'`",
                      refused.stderr)
        other = self.run_tool("vmre.py", "scan", "--endpoint-file", self.root / "nothing")
        self.assertIn("open-session.py SESSION_FOLDER", other.stderr)
        self.assertNotIn("has ended", other.stderr)
        self.assertEqual(self.run_tool("open-session.py", self.root).returncode, 2)

    def test_the_home_folder_may_be_written_as_start_live_session_answers_it(self):
        (self.session / opened.ENDPOINT).write_text("http://127.0.0.1:9\n")
        # reb-api is a stand-in that shows what it was given and ends.
        (self.root / "reb-api").write_text('#!/bin/sh\necho "given $*" >&2\nexit 2\n')
        (self.root / "reb-api").chmod(0o755)
        shown = self.run_tool("vmre.py", "scan", "--endpoint-file", "~/a session/research-ui.endpoint",
                              "--reb-api", self.root / "reb-api", env={"HOME": str(self.root)})
        self.assertIn(f"--endpoint-file {self.session}/research-ui.endpoint", shown.stderr)
        self.assertIn("if that session has ended, open it with", shown.stderr)


if __name__ == "__main__":
    unittest.main()
