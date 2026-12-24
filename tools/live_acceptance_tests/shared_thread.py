"""The cases of documents that share a stopped thread, on a made-up browser: a right one passes, the older ones do not."""

from __future__ import annotations

import re
import threading
import unittest
from unittest import mock

from live_acceptance import shared_thread as shared
from live_acceptance.evidence import ApiError
from live_acceptance.fixture import Fixture
from live_acceptance_tests.own_sessions import Quiet

BEAT = 0.01


class Browser(Fixture):
    """The pages, their server and the back end. `keeps` is the fault: a stop outlives its closed tab."""

    def __init__(self, keeps: bool = False, clear: str = "navigated", alone: bool = False, allowed: bool = True) -> None:
        super().__init__()
        self.keeps, self.clear, self.alone, self.allowed = keeps, clear, alone, allowed
        self.pages: dict[str, dict] = {}
        self.base, self.selected, self.last_clear = "", "", None
        self.stopped = False
        self.records: list[dict] = []
        self.ended = threading.Event()

    @property
    def origin(self) -> str:
        return "http://127.0.0.1:1"

    def say(self, name: str) -> None:
        with self._changed:
            self._beacons.setdefault(name, []).append(None)
            self._changed.notify_all()

    def beat(self) -> None:
        while not self.ended.wait(BEAT):
            for query in list(self.pages):
                if not self.stopped or (self.alone and query != self.selected):
                    self.say(f"pausing:beat:{query}")

    def show(self, query: str, frame: str = "top") -> None:
        self.pages[query] = {"id": str(len(self.pages) + 1), "frame": frame,
                             "url": f"{self.origin}/pausing/case.html?{query}"}
        self.say(f"pausing:open:{query}")

    def open_url(self, url: str) -> dict:
        page, self.base = re.fullmatch(r".*/pausing/(.*)\.html\?(.*)", url).groups()
        self.pages.clear()
        for part in (("-kept", "-removed") if page == "other-site" else ("",)):
            self.show(self.base + part, "child" if part else "top")
        return {}

    def release(self, name: str) -> None:
        assert name == f"pausing:let-go:{self.base}", name
        opened = f"{self.base}-opened"
        self.go(opened if opened in self.pages else f"{self.base}-removed")

    def go(self, query: str) -> None:
        self.pages.pop(query)
        if query == self.selected and not self.keeps:
            self.selected, self.stopped, self.last_clear = "", False, "navigated"
            self.records.append({"debugger_observation": {"detail": {"phase": "detach", "clear": self.clear}}})

    def events(self, types: str) -> list[dict]:
        assert types == "debugger_attached", types
        return [{"debugger_observation": {"detail": {"phase": "attach", "clear": None}}}, *self.records]

    def get(self, path: str) -> dict:
        if path == "/api/native-console":
            return {"targets": list(self.pages.values())}
        if path == "/api/browser/tabs":
            return {"tabs": [{"index": index, "title": f"pausing {query}"} for index, query in enumerate(self.pages)]}
        assert path == "/api/native-debugger", path
        return {"availability": "available", "document": {"target_id": "1"} if self.selected else None,
                "paused": self.stopped, "last_clear": self.last_clear, "pause": {"lease_id": "9"} if self.stopped else None}

    def post(self, path: str, body: dict) -> dict:
        action = body["action"]
        if path == "/api/browser/actions":
            if not self.allowed:
                raise ApiError(409, "dependency_unavailable", "Accessibility is not granted")
            if action == "click":
                assert body["name"] in (shared.TAB, shared.WINDOW), body
                self.show(f"{self.base}-opened")
            else:
                self.go(list(self.pages)[body["index"]])
            return {}
        if action == "select_document":
            self.selected = next(query for query, page in self.pages.items() if page["id"] == body["target_id"])
            self.last_clear, self.stopped = None, False
        else:
            assert action == "pause", action
            self.stopped = True
        return {"status": "ok"}


class SharedThread(unittest.TestCase):
    def found(self, browser: Browser) -> list[str]:
        report = Quiet("offline")
        beating = threading.Thread(target=browser.beat, daemon=True)
        beating.start()
        with mock.patch.multiple(shared, LOOK_SECONDS=0.3, STILL_SECONDS=0.1, SETTLE_SECONDS=0.02):
            shared.check(report, "#1", browser, browser)
        browser.ended.set()
        beating.join()
        self.assertEqual(len(report.lines), len(shared.WAYS))
        return [f"{line.status} {line.detail}" for line in report.lines]

    def test_a_browser_that_lets_the_thread_go_passes_every_case(self):
        for said in self.found(Browser()):
            self.assertTrue(said.startswith("PASS"), said)

    def test_a_stop_that_outlives_its_document_fails_every_case(self):
        for said in self.found(Browser(keeps=True)):
            self.assertTrue(said.startswith("FAIL"), said)
            for part in ("still held the debugger", "paused is True", "last_clear is None", "goes on is False"):
                self.assertIn(part, said)

    def test_evidence_that_names_a_lost_browser_is_told(self):
        for said in self.found(Browser(clear="peer_lost")):
            self.assertEqual(said, "FAIL the end in the evidence is ['peer_lost'], expected ['navigated']")

    def test_documents_that_share_no_thread_prove_nothing(self):
        for said in self.found(Browser(alone=True)):
            self.assertIn("stood still while this one was stopped is False", said)

    def test_only_what_needs_the_permission_is_skipped_without_it(self):
        found = self.found(Browser(allowed=False))
        self.assertEqual([said.split()[0] for said in found], ["PASS", "SKIP", "SKIP", "SKIP", "SKIP"])
        self.assertIn("Accessibility", found[1])
