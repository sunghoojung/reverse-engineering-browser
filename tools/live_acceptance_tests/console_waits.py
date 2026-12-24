"""The cases of a command that waits for a busy page, on a made-up page: a right browser passes, older ones do not."""

from __future__ import annotations

import re
import threading
import time
import unittest
from unittest import mock

from live_acceptance import console_waits as waits
from live_acceptance.evidence import ApiError
from live_acceptance.fixture import Fixture
from live_acceptance_tests.own_sessions import Quiet

URLS = {"5": "/pausing/waits.html?top", "6": "/pausing/waits.html?child", "7": "/pausing/waits-parent.html"}


class Browser(Fixture):
    """The page, its server and the back end. `expires` answers a command after that long, and drops it."""

    def __init__(self, expires: float | None = None, stops: bool = True, names: bool = True,
                 allowed: bool = True) -> None:
        super().__init__()
        self.origin_text, self.expires, self.stops = "http://127.0.0.1:1", expires, stops
        self.names, self.allowed = names, allowed
        self.asks = False
        self.ran: list[str] = []
        self.busy_until = 0.0
        self.waiting = False
        self.interrupted = threading.Event()

    @property
    def origin(self) -> str:
        return self.origin_text

    def say(self, name: str) -> None:
        with self._changed:
            self._beacons.setdefault(name, []).append(None)
            self._changed.notify_all()

    def open_url(self, url: str) -> dict:
        self.say("waits:open:" + ("child" if "parent" in url else url.split("?")[1]))
        return {}

    def get(self, path: str) -> dict:
        if path == "/api/browser/tabs":
            if not self.allowed:
                raise ApiError(503, "dependency_unavailable", "Accessibility is not granted")
            return {"tabs": []}
        listing = {"binding_id": "7", "targets": [
            {"id": number, "url": self.origin + url, "frame": "child" if number == "6" else "top"}
            for number, url in URLS.items()]}
        if self.waiting and self.asks and self.names:
            listing |= {"dialog": {"kind": "confirm"}, "message": "Answer it (browser_action answer_dialog)."}
        return {**listing, "command": {"state": "running"}} if self.waiting else listing

    def post(self, _path: str, body: dict) -> dict:
        action = body["action"]
        if action == "answer_dialog":
            self.ran.append("yes")
            self.asks = False
            return {"ok": True}
        if action == "connect_live":
            return {"session_id": "1"}
        if action == "interrupt":
            self.interrupted.set()
            return {"command": "stopping"}
        if action == "stop":
            return {}
        source = body["source"] if action == "evaluate" else body["command"]["source"]
        answer = self.answer(source)
        if action == "evaluate" or answer["status"] != "ok":
            return answer
        return {"status": "ok", "runtime": {"status": "ok", "value": {"type": "number", "text": answer["text"]}}}

    def answer(self, source: str) -> dict:
        refused = self.wait()
        if refused:
            return refused
        if held := re.match(r"hold\('([^']+)', (\d+)\)", source):
            name, seconds = held[1], int(held[2]) / 1000
            self.busy_until = time.monotonic() + seconds
            self.say("waits:holding:" + name)
            threading.Timer(seconds, self.say, ["waits:free:" + name]).start()
            return {"status": "ok", "text": "1"}
        if "confirm(" in source:
            self.asks = True
            self.say("waits:asks")
            return {"status": "ok", "text": "1"}
        self.ran += re.findall(r"ran\.push\('([^']+)'\)", source)
        for name in re.findall(r"REB\.beacon\('([^']+)'\)", source):
            self.say(name)
        counted = re.search(r"times\('([^']+)'\)", source)
        return {"status": "ok", "text": str(self.ran.count(counted[1])) if counted else "42"}

    def wait(self) -> dict | None:
        """What the command is answered when the page never begins with it."""
        self.waiting, sent = True, time.monotonic()
        self.interrupted.clear()
        try:
            while self.asks or time.monotonic() < self.busy_until:
                if self.expires is not None and time.monotonic() > sent + self.expires:
                    return {"status": "timeout", "text": "Command expired while waiting for the renderer"}
                if self.stops and self.interrupted.is_set():
                    return {"status": "stopped", "text": waits.NEVER_BEGAN}
                if self.stops and self.gate("waits:leave").is_set():
                    return {"status": "stale_target", "text": f"The browser's answer: {waits.GONE}."}
                time.sleep(0.005)
            return None
        finally:
            self.waiting = False


class ConsoleWaits(unittest.TestCase):
    def found(self, browser: Browser) -> dict[str, str]:
        report = Quiet("offline")
        # The page is busy for a moment here, and the cases are the same.
        with mock.patch.multiple(waits, HOLD_MS=600, LATER=0.05, WAITED=0.2, NAMED_SECONDS=0.5):
            waits.check(report, "#1", browser, browser)
        self.assertEqual(len(report.lines), 5)
        return {line.case: f"{line.status} {line.detail}" for line in report.lines}

    def test_a_browser_that_waits_passes_every_case(self):
        for case, said in self.found(Browser()).items():
            with self.subTest(case):
                self.assertTrue(said.startswith("PASS"), said)

    def test_a_command_that_is_thrown_away_fails_every_case(self):
        for case, said in self.found(Browser(expires=0.1)).items():
            with self.subTest(case):
                self.assertTrue(said.startswith("FAIL"), said)
                self.assertIn("timeout", said)

    def test_a_stop_that_only_waits_is_named(self):
        found = self.found(Browser(stops=False))
        self.assertIn("PASS", found["evaluate on a page busy for 0 s"])
        self.assertIn("the times it ran once the page was free is '1'", found["Stop of a command that waits for a busy page"])
        self.assertIn("the times it ran is 1", found["a busy page that goes elsewhere while a command waits"])

    def test_a_dialog_that_the_state_does_not_name_is_a_fault(self):
        found = self.found(Browser(names=False))["a command that waits behind a dialog"]
        self.assertIn("FAIL", found)
        self.assertIn("the dialog of the Console's state is None", found)

    def test_no_dialog_is_opened_that_nothing_could_answer(self):
        browser = Browser(allowed=False)
        self.assertIn("SKIP", self.found(browser)["a command that waits behind a dialog"])
        self.assertFalse(browser.asks)

    def test_a_page_that_was_not_busy_proves_nothing(self):
        kept = {"status": "ok", "text": "1", "seconds": 2.7, "freed": True, "times": "1"}
        self.assertEqual(waits.judge_once(kept), [])
        self.assertEqual(waits.judge_once({**kept, "seconds": 0.1}),
                         ["it was answered after 0.1 s, with the page busy for 3.0 s"])
        self.assertEqual(waits.judge_once({**kept, "times": "2"}), ["the times it ran is '2', expected '1'"])
        stopped = {"status": "stopped", "text": waits.NEVER_BEGAN, "seconds": 0.1, "still_busy": True, "freed": True,
                   "times": "0"}
        self.assertEqual(waits.judge_stopped(stopped), [])
        self.assertEqual(waits.judge_stopped({**stopped, "still_busy": False}),
                         ["it was answered 0.1 s after Stop, with the page free again"])
        self.assertEqual(len(waits.judge_stopped({**stopped, "text": "It may still be running", "seconds": 5.1})), 2)
