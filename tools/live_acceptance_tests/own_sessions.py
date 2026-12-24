"""The areas that run sessions of their own judge a stored session's records, here made-up ones."""

from __future__ import annotations

from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace
import unittest

from live_acceptance import accounts, ends, workers
from live_acceptance.report import Line, Report
from live_acceptance.stored import decode_stream_end

VECTORS = Path(__file__).resolve().parents[2] / "protocol" / "capture-stream-end-v1.vectors.json"


class Stored:
    """A stored session's records and answers, without its files."""

    def __init__(self, events: list[dict], stop: dict | None = None, answers: dict | None = None,
                 log: str = "") -> None:
        self.stored, self.stop, self.answers, self.log = events, stop or {}, answers or {}, log

    def events(self):
        return iter(self.stored)

    def broker_stop(self) -> dict:
        return self.stop

    def browser_log(self) -> str:
        return self.log

    @contextmanager
    def reading(self, _backend):
        yield SimpleNamespace(get=lambda path, **_: self.answers[path], summary=lambda: self.answers["summary"])


class Quiet(Report):
    """A report that prints nothing: the failures here are made on purpose."""

    def add(self, status: str, issue: str, case: str, detail: str) -> None:
        self.lines.append(Line(status, issue, case, detail))


def context() -> SimpleNamespace:
    return SimpleNamespace(report=Quiet("offline"), backend=Path("backend"))


def failures(report: Report) -> list[str]:
    return [line.detail for line in report.lines if line.status == "FAIL"]


class StreamEnds(unittest.TestCase):
    def test_the_shared_vectors_decode(self):
        for vector in json.loads(VECTORS.read_text())["vectors"]:
            if not vector["valid"]:
                continue
            with self.subTest(vector["name"]):
                end, fields = decode_stream_end({"payload": vector["hex"]}), vector["fields"]
                self.assertEqual(
                    [end.reason, *(str(value) for value in (end.process, end.excluded, end.first, end.last,
                                                            end.queue_drops, end.burned, end.refused, end.unpublished))],
                    [fields[name] for name in ("reason_name", "stream_process_id", "excluded_events", "first_sequence",
                                               "last_sequence", "queue_drops", "burned_sequences", "refused_events",
                                               "unpublished_events")])

    @staticmethod
    def end(process: int, reason: int, last: int = 5, drops: int = 0, unpublished: int = 0) -> dict:
        words = (1, last, drops, 0, 0, unpublished)
        payload = (b"\x01\0\x40\0" + reason.to_bytes(2, "little") + b"\0\0" + process.to_bytes(4, "little") + bytes(4)
                   + b"".join(word.to_bytes(8, "little") for word in words))
        return {"type": "capture_stream_end", "process_id": 1, "payload": payload.hex()}

    FLUSH = "REB_TRANSPORT_FLUSH session=1 sent=9 spill_dropped=0 after_close=0\n"

    @staticmethod
    def cookies(count: int, api: int = 2, flags: int = 16) -> dict:
        payload = bytes((3, 0, 128, 0, api, flags, 1, 0)) + count.to_bytes(4, "little") + bytes(116)
        return {"type": "script_cookie", "process_id": 2, "payload": payload.hex()}

    def judge(self, events: list[dict], reads: tuple = (1, 1, 2, 4, 1), killed: int | None = None, log: str = FLUSH,
              verdict: str = "complete_with_named_exclusions", causes: tuple = (), case: str = "Brave quit",
              page: int | None = 2) -> list[str]:
        stored = Stored([{"type": "request", "process_id": 1}, {"type": "request", "process_id": 2},
                         *(self.cookies(count) for count in reads), *events],
                        answers={"/api/session/completeness": {"verdict": verdict, "causes": [
                            {"code": code, "certainty": certainty} for code, certainty in causes]}}, log=log)
        launched = SimpleNamespace(directory=stored, killed=killed, page=page)
        judged, original = context(), ends.Ended
        ends.Ended = lambda directory: directory
        try:
            ends.check(judged, case, launched, 1)
        finally:
            ends.Ended = original
        return failures(judged.report)

    def test_each_stream_needs_its_own_whole_end_record(self):
        whole = [self.end(1, 4), self.end(2, 4)]
        self.assertEqual(self.judge(whole), [])
        self.assertIn("page process 2 has 0 final end records", self.judge([self.end(1, 4)])[0])
        self.assertIn("the browser stream has no end record", self.judge([self.end(2, 4)])[0])
        self.assertIn("ended with clean_stop", self.judge([self.end(1, 1), self.end(2, 4)])[0])
        self.assertIn("3 queue drops", self.judge([self.end(1, 4), self.end(2, 4, drops=3)])[0])
        self.assertIn("does not say that it delivered its queue", self.judge(whole, log="ended")[0])
        self.assertIn("left records out", self.judge(whole, log=self.FLUSH.replace("dropped=0", "dropped=2"))[0])
        self.assertIn("the verdict names browser_end_missing",
                      self.judge(whole, causes=(("browser_end_missing", "unproven"),))[0])
        self.assertIn("the verdict is unproven", self.judge(whole, verdict="unproven")[0])

    def test_every_orderly_end_asks_the_page_for_its_last_counts(self):
        # A name's records and a write are no reads.
        others = [self.cookies(9, flags=0), self.cookies(1, api=1)]
        for case, wanted in ends.CASES.items():
            if case == "page process killed":
                continue
            with self.subTest(case):
                reason = {"session_expired": 3, "browser_shutdown": 4}[max(wanted.reasons - {"clean_stop"})]
                stored = [*others, self.end(1, reason), self.end(2, 2 if wanted.page_first else reason)]
                log = "" if reason == 3 else self.FLUSH
                if reason == 3:
                    self.assertEqual(self.judge(stored, case=case, log=log), ["the broker stopped for None"])
                    continue
                self.assertEqual(self.judge(stored, case=case), [])
                self.assertEqual(self.judge(stored, reads=(1, 1, 2, 4), case=case),
                                 ["8 of the page's 9 cookie reads are counted"])
                self.assertEqual(self.judge([*stored, self.gap()], case=case),
                                 ["the store names native_script_cookie_reads_unwritten"])

    def test_a_stop_of_the_browser_alone_must_find_its_page_alive(self):
        case, early = "Brave stopped by SIGTERM", [self.end(1, 4), self.end(2, 2)]
        self.assertIn("page process 2 ended with process_exit", self.judge(early, case=case)[0])
        self.assertEqual(self.judge(early, case=case, page=3), [])

    @staticmethod
    def gap(reason: str = "native_script_cookie_reads_unwritten") -> dict:
        return {"type": "gap", "process_id": 2, "payload": reason.encode().hex()}

    def test_a_killed_page_process_says_that_its_last_count_is_lost(self):
        def judge(*events: dict, killed: int = 2, **more) -> list[str]:
            told = {"reads": (1, 1, 2, 4), "verdict": "incomplete", "causes": (("named_gap", "loss"),)} | more
            return self.judge([self.end(1, 4), *events], killed=killed, case="page process killed", **told)

        whole = (self.gap(), self.end(2, 2, unpublished=1))
        self.assertEqual(judge(*whole), [])
        self.assertIn("ended with browser_shutdown", judge(self.gap(), self.end(2, 4))[0])
        self.assertIn("the killed page process 3 left no end record", judge(self.gap(), self.end(2, 4), killed=3)[0])
        self.assertIn("8 of the killed page's 9 cookie reads are counted and its gaps are []", judge(whole[1])[0])
        self.assertIn("its gaps are ['native_script_cookie_reads_unwritten', 'native_gap_reasons_unwritten']",
                      judge(self.gap(), self.gap("native_gap_reasons_unwritten"), whole[1])[0])
        self.assertEqual(judge(self.gap("200"), *whole), [])
        self.assertIn("the verdict is incomplete: ['named_gap', 'sequence_gaps']",
                      judge(*whole, causes=(("named_gap", "loss"), ("sequence_gaps", "loss")))[0])
        self.assertIn("the verdict is complete", judge(*whole, verdict="complete", causes=())[0])


class SamplingAccounts(unittest.TestCase):
    WINDOWS = 5
    OMITTED = 1_000_000

    def events(self) -> list[dict]:
        found = []
        for window in range(self.WINDOWS):
            start = window * 1_000_000_000
            found += [{"type": "wasm_dispatch_observation", "monotonic_time_ns": str(start + index)} for index in range(64)]
            found += [{"type": "wasm_dispatch_overflow", "monotonic_time_ns": str(start + 100 + index),
                       "payload": (b"\x01\0\x20\0\x01" + bytes(27)).hex()} for index in range(32)]
            found += [{"type": "gap"}, self.omitted(start + 999_000_000, self.OMITTED)]
        return found

    @staticmethod
    def omitted(moment: int, count: int) -> dict:
        payload = b"\x01\0\x20\0\x02" + bytes(19) + count.to_bytes(4, "little") + bytes(4)
        return {"type": "wasm_dispatch_overflow", "monotonic_time_ns": str(moment), "payload": payload.hex()}

    def judge(self, events: list[dict], steps: int, milliseconds: float = 100, drops: int = 0,
              codes: tuple = ("named_gap",)) -> list[str]:
        stop = {"schema": "reb-broker-stop-v2", "counters": {"queue_drops": drops, "named_gaps": self.WINDOWS}}
        judged = context()
        accounts.check(judged, Stored(events, stop, {"summary": {"checks": [{"code": code} for code in codes]}}), steps,
                       milliseconds)
        return failures(judged.report)

    def test_the_counts_must_be_the_page_s_steps(self):
        steps = self.WINDOWS * (64 + 32 + self.OMITTED)
        self.assertEqual(self.judge(self.events(), steps), [])
        self.assertIn(f"page: {steps + 1:,} steps", self.judge(self.events(), steps + 1)[0])
        # The larger of two counts of one window stands; a second one is not added.
        repeated = [*self.events(), self.omitted(4_999_500_000, self.OMITTED - 7)]
        self.assertEqual(self.judge(repeated, steps), [])
        self.assertIn("expected 64 in each", self.judge(self.events()[1:], steps - 1)[0])
        self.assertIn("ns a step", self.judge(self.events(), steps, milliseconds=1000)[0])

    def test_a_named_gap_is_not_a_queue_drop(self):
        steps = self.WINDOWS * (64 + 32 + self.OMITTED)
        self.assertIn("queue_drops 5", self.judge(self.events(), steps, drops=5)[0])
        self.assertIn("['named_gap', 'queue_drops']", self.judge(self.events(), steps, codes=("named_gap", "queue_drops"))[0])


class WorkerSites(unittest.TestCase):
    def test_every_realm_has_one_site_at_its_switch(self):
        sites = json.loads(workers.sites_text())["sites"]
        self.assertEqual([len(sites), sorted(workers.EXPECTED)], [len(workers.SCRIPTS), sorted(workers.SCRIPTS)])
        self.assertEqual(len({site["source_sha256"] for site in sites}), len(sites), "each realm's text is its own")
        for name, found in zip(workers.SLOTS, sites, strict=True):
            source = workers.SCRIPTS[name]
            self.assertTrue(source[found["anchor_offset"]:].startswith("switch ("), name)
            self.assertEqual(found["source_sha256"], hashlib.sha256(source.encode("utf-16-le")).hexdigest())
            self.assertEqual(found["source_length"], len(source))
        text = workers.sites_text()
        self.assertEqual(text, json.dumps(json.loads(text), sort_keys=True, separators=(",", ":")))
