"""The pausing cases read a stand-in browser that answers as the contract says, and refuse the old one.

`OLDER` is what the browser before 2026-12-23 gave on the same pages, taken from
live runs of 2026-12-23. Every answer of the stand-in is checked against
`protocol/openapi.json`, so a case that reads a field the contract does not have
fails here and not in front of a release browser.
"""

from __future__ import annotations

import json
from pathlib import Path
import unittest
from unittest import mock

from live_acceptance import pausing, pausing_cases as cases
from live_acceptance.pausing_page import CASES as PAGE_SCRIPT, LATE, Tab, line

OPENAPI = Path(__file__).resolve().parents[2] / "protocol/openapi.json"
SCHEMAS = json.loads(OPENAPI.read_text())["components"]["schemas"]
HEAP = cases.HEAP_BYTES


def misfits(value: object, schema: dict, at: str = "answer") -> list[str]:
    """Where a value is not what the schema allows: names, needed fields and enums."""
    if "$ref" in schema:
        return misfits(value, SCHEMAS[schema["$ref"].rsplit("/", 1)[1]], at)
    for key in ("oneOf", "anyOf"):
        if key in schema:
            found = [misfits(value, each, at) for each in schema[key]]
            return min(found, key=len)
    if value is None:
        kind = schema.get("type")
        return [] if kind == "null" or "null" in (kind or ()) or None in schema.get("enum", ()) else [f"{at} is null"]
    if schema.get("type") == "null":
        return [f"{at} is not null"] * 99
    if "enum" in schema and value not in schema["enum"]:
        return [f"{at} is {value!r}"]
    if isinstance(value, list):
        rows = schema.get("items", {})
        return [each for index, item in enumerate(value) for each in misfits(item, rows, f"{at}.{index}")]
    if not isinstance(value, dict) or "properties" not in schema:
        return []
    known = schema["properties"]
    found = [f"{at}.{name} is not in the contract" for name in value if name not in known]
    found += [f"{at}.{name} is missing" for name in schema.get("required", ()) if name not in value]
    return found + [each for name in value if name in known
                    for each in misfits(value[name], known[name], f"{at}.{name}")]


def row(name: str, text: str, kind: str = "string", object_id: str | None = None, **fields: object) -> dict:
    return {"name": name, "kind": kind, "text": text, "truncated": False, "object_id": object_id, **fields}


def value(text: str, kind: str = "string", object_id: str | None = None, **fields: object) -> dict:
    return {"kind": kind, "text": text, "truncated": False, "object_id": object_id, "threw": False, **fields}


def frame(index: int, name: str, scopes: dict[str, str], **fields: object) -> dict:
    """One frame, with its scopes as type and object id."""
    return {"index": index, "function_name": name, "script_id": 7, "line": 3, "column": 0, "this_object_id": "0",
            "scopes_total": len(scopes),
            "scopes": [{"type": kind, "object_id": object_id} for kind, object_id in scopes.items()], **fields}


def pause(*frames: dict, reason: str = "breakpoint", recorded: int = 0, **fields: object) -> dict:
    count = recorded or len(frames)
    return {"reason": reason, "breakpoint_id": "1", "lease_id": "9", "frames_recorded": count, "async_frames": 0,
            "frames_omitted": count - len(frames), "frames_truncated": count > len(frames), "frames": list(frames),
            "async_stack": [], "exception": None, **fields}


class Browser:
    """One stopped page: its pause, the rows of its objects and what its expressions give."""

    def __init__(self, stop: dict, objects: dict[str, dict] | None = None, values: dict[str, dict] | None = None,
                 errors: dict[str, str] | None = None) -> None:
        self.stop, self.objects, self.values = stop, objects or {}, values or {}
        self.errors, self.breakpoints, self.misfits = errors or {}, [], []
        self.selected, self.replaced, self.pending = "5", None, False

    def give(self, answer: dict, schema: str, required: bool = True) -> dict:
        rules = dict(SCHEMAS[schema])
        if not required:
            # The state's many other fields are none of these cases' business.
            rules.pop("required", None)
        self.misfits += misfits(answer, rules)
        return answer

    def get(self, path: str) -> dict:
        assert path == "/api/native-debugger", path
        state = {"availability": "available", "renderer": "answering", "pause": self.stop,
                 "document": {"target_id": self.selected, "frame": "top"}, "replaced_document": self.replaced,
                 "paused": self.stop is not None, "breakpoints": self.breakpoints, "pause_pending": self.pending}
        return self.give(state, "NativeDebuggerState", False)

    def post(self, path: str, body: dict) -> dict:
        assert path == "/api/native-debugger/actions", path
        answer = {"action": body["action"], "status": "ok", "reason": None, "active_indication": "on",
                  "paused": self.stop is not None, "resumed": False, "lease": None, "pause": None, "breakpoint": None,
                  "value": None, "properties": None}
        return self.give({**answer, **getattr(self, body["action"])(body)}, "NativeDebuggerActionResult")

    def select_document(self, body: dict) -> dict:
        self.replaced = self.selected if self.selected not in (None, body["target_id"]) else None
        self.selected = body["target_id"]
        return {}

    def release_document(self, _body: dict) -> dict:
        resumed, self.stop, self.selected = self.stop is not None, None, None
        return {"paused": False, "resumed": resumed}

    def set_breakpoint(self, body: dict) -> dict:
        condition = body.get("condition")
        if body.get("script_id", 7) != 7:
            return {"status": "invalid_input", "reason": "No statement of that script is at this position."}
        if condition in self.errors and self.errors[condition].startswith("SyntaxError"):
            return {"status": "invalid_input", "reason": self.errors[condition]}
        kept = {"breakpoint_id": str(len(self.breakpoints) + 1), "kind": "conditional" if condition else "line",
                "resolved": True, "hits": 0, "script_id": 7, "line": body["line"], "column": 0,
                "condition_set": bool(condition), "logpoint": False, "url": body.get("url"),
                "condition_error": self.errors.get(condition)}
        self.breakpoints.append(kept)
        return {"breakpoint": kept}

    def remove_breakpoint(self, body: dict) -> dict:
        self.breakpoints = [each for each in self.breakpoints if each["breakpoint_id"] != body["breakpoint_id"]]
        return {}

    def pause_on_exceptions(self, _body: dict) -> dict:
        return {}

    def resume(self, _body: dict) -> dict:
        self.stop = None
        return {"paused": False, "resumed": True}

    def evaluate_on_frame(self, body: dict) -> dict:
        return {"value": self.values[body["expression"]]}

    def get_properties(self, body: dict) -> dict:
        found, offset = self.objects[body["object_id"]], body["offset"]
        rows = found["rows"](offset, body.get("limit", 64)) if callable(found["rows"]) else found["rows"][offset:]
        return {"properties": {"object_id": body["object_id"], "offset": offset, "next_offset": None,
                               "total": found.get("total", len(rows)), "items": rows}}


class Quiet(Browser):
    """A frame that runs nothing until it is released, beside a busy parent that nothing stops."""

    def __init__(self) -> None:
        super().__init__(None, values={"parent.rounds": value("410", "number")})

    def events(self, _types: str) -> list[dict]:
        return []

    def pause(self, _body: dict) -> dict:
        self.pending = True
        return {}

    def resume(self, body: dict) -> dict:
        if "lease_id" in body or not self.pending:
            return {"status": "not_paused"}
        self.pending = False
        return {"reason": "The waiting pause was taken back. The page had not stopped."}

    def release(self, name: str) -> None:
        assert name == "pausing:quiet", name
        self.stop = pause(frame(0, "idle", LOCAL, line=line("idle")), reason="pause" if self.pending else "breakpoint")
        self.pending = False


class Loop(Browser):
    """A page in a long script, which a pause stops where it is, and which meets its breakpoint afterwards."""

    def __init__(self) -> None:
        super().__init__(None)

    def release(self, name: str) -> None:
        assert name == "pausing:busy", name

    def pause(self, _body: dict) -> dict:
        self.stop = pause(frame(0, "", LOCAL, line=line("busy")), reason="pause")
        return {}

    def resume(self, _body: dict) -> dict:
        self.stop = pause(frame(0, "idle", LOCAL, line=line("idle")), lease_id="10")
        return {"paused": False, "resumed": True}


class Held(Tab):
    """A tab on the stand-in, whose script is known and whose page runs once it is resumed."""

    def __init__(self, browser: Browser, target: str = "5") -> None:
        self.api, self.target, self.case, self.query = browser, target, "gone", "gone"
        self.fx = type("Fixture", (), {"origin": "http://127.0.0.1", "wait_beacons": lambda *_: set(),
                                       "release": lambda _, name: browser.release(name)})()

    def script(self) -> int:
        return 7

    def runs(self, seconds: float = 5) -> bool:
        return self.api.stop is None


def scope(*rows: dict) -> dict[str, dict]:
    return {"1": {"rows": list(rows)}}


def numbers(count: int):
    return lambda offset, limit: [row(str(index), str(index), "number")
                                  for index in range(offset, min(offset + limit, count))]


LOCAL = {"local": "1"}
CONTRACT = {
    "gone": Browser(pause(frame(0, "inner", {"local": "1", "closure": "2"}), frame(1, "gone", {"local": "3"})), {
        "1": {"rows": [row("local", "4", "number")]},
        "2": {"rows": [row("token", "", "unavailable")]}, "3": {"rows": [row("token", '"tok-abc"')]}}),
    "early": Browser(pause(frame(0, "early", LOCAL)),
                     scope(row("before", "1", "number"), row("later", "", "unavailable"))),
    "odd": Browser(pause(frame(0, "odd", LOCAL)),
                   scope(row("plain", '"seen"'), row("broken", '"a\ufffdb"', lone_surrogates=1)),
                   {"(globalThis.ran = 1, broken)": value('"a\ufffdb"', lone_surrogates=1),
                    "globalThis.ran": value("1", "number")}),
    "many": Browser(pause(frame(0, "many", LOCAL)), {
        **scope(row("list", "Array(10000)", "array", "4")), "4": {"rows": numbers(10000), "total": 10002}}),
    "contents": Browser(pause(frame(0, "contents", LOCAL)), {
        **scope(row("map", "Map(2)", "map", "4"), row("set", "Set(1)", "set", "5"),
                row("settled", "Promise", "promise", "6"), row("holder", "Holder", "object", "7")),
        "4": {"rows": [row("[[Entries]][0]", '{"a" => 1}', "object", "8", slot="internal"),
                       row("[[Entries]][1]", '{"b" => 2}', "object", "9", slot="internal")]},
        "5": {"rows": [row("[[Entries]][0]", "5", "number", slot="internal")]},
        "6": {"rows": [row("[[PromiseState]]", "fulfilled", slot="internal"),
                       row("[[PromiseResult]]", "7", "number", slot="internal")]},
        "7": {"rows": [row("open", "1", "number", slot="own"), row("#secret", "held", slot="private")]}}),
    "locals": Browser(pause(frame(0, "stop", LOCAL), frame(1, "$run", {"wasm_expression_stack": "0", "local": "4"})), {
        "4": {"rows": [row("$var0", "41", "number", wasm_type="i32"),
                       row("$var1", "-3n", "bigint", wasm_type="i64")]}}),
    "untouched": Browser(pause(frame(0, "untouched", LOCAL), reason="exception", exception=value(
        "Error: kept\n    at Object.untouched", "error", "4", uncaught=False)), {
        **scope(row("hidden", "Error: [message not read]\n    at Object.untouched", "error", "5"),
                row("behind", "Error [name not read]: kept\n    at Object.untouched", "error", "6"),
                row("stored", "Error [name not read]: [message not read]\n    at Object.untouched", "error", "7"),
                row("thrown", "Error: kept\n    at Object.untouched", "error", "4")),
        "4": {"rows": [row("stack", "(getter)", "accessor"), row("message", "kept")]}},
        {"ran": value("0", "number")}),
    "exports": Browser(pause(frame(0, "globalThis.late", LOCAL)), {
        **scope(row("space", "Module", "object", "4")),
        "4": {"rows": [row("early", "1", "number"), row(
            "later", "(not available: ReferenceError: later is not defined)", "unavailable")]}}),
    "idle&let-go": Browser(pause(frame(0, "idle", LOCAL))),
    "idle&quiet": Quiet(),
    "deep": Browser(pause(frame(0, "deep", LOCAL), recorded=302), {"4": {"rows": [row("deep", "1", "number")]}},
                    {"({deep: 1})": value("Object", "object", "4")}),
    "waited": Browser(pause(frame(0, "waited", LOCAL), async_frames=1, async_stack=[
        {"cause": "await", "function_name": "waited", "script_id": 7, "line": 2, "column": 4}])),
    "idle&condition": Browser(pause(frame(0, "idle", LOCAL)), errors={
        "rounds ===": "SyntaxError: Unexpected end of input",
        "nowhere.x > 1": "ReferenceError: nowhere is not defined"}),
    "name": Browser(pause(frame(0, "f\ufffdn", LOCAL, function_name_lone_surrogates=1))),
    "thrown": Browser(pause(frame(0, "thrown", LOCAL), reason="exception", exception=value(
        '"bad \ufffd text"', lone_surrogates=1, uncaught=False))),
    "heap": Browser(pause(frame(0, "heap", LOCAL)), {
        **scope(row("view", f"Uint8Array({HEAP})", "typedarray", "4")),
        "4": {"rows": numbers(HEAP), "total": HEAP + 3}},
        {"view.length": value(str(HEAP), "number")}),
}
UNREAD = {"status": "command_outcome_unknown", "seconds": 2.0, "total": None, "count": 0}
OLDER = {
    "gone": ({"inside": row("token", "undefined", "undefined"), "outside": row("token", '"tok-abc"')},
             "its kind inside is 'undefined'"),
    "early": ({"later": row("later", "undefined", "undefined"), "before": row("before", "1", "number")},
              "the kind of a variable before its line is 'undefined'"),
    "odd": ({"plain": None, "broken": None, "status": "invalid_input", "value": None, "ran": "1"},
            "an evaluation that ran is ('invalid_input', '1')"),
    "many": ({"total": 4096, "last": "None"}, "total 4096"),
    "contents": ({"map": {}, "set": {}, "settled": {}, "holder": {"open": "1"}},
                 "holder has None as #secret"),
    "locals": ({"rows": []}, "the locals is []"),
    "untouched": ({"stopped": True, "thrown": "None", "hidden": "Error", "behind": "3: kept", "stored": "Error",
                   "stack": "string", "ran": "5"}, "how often the page's own code ran is '5'"),
    # At another stop, since it takes no URL. It could not open the module at all.
    "exports": ({"stopped": True, "early": None, "later": None}, "the kind of the one that did not is None"),
    "idle&let-go": ({"stopped": True, "resumed": False, "runs": True, "holds": True, "from": False},
                    "resumed of a release while paused is False"),
    "idle&quiet": ({"waited": None, "beside": 1, "status": "not_paused", "resumed": False, "waits": None,
                    "afterwards": 0, "reason": None, "line": None, "rounds": "None"},
                   "a resume without a lease is ('not_paused', False)"),
    "deep": ({"frames": 302, "object": False, "deep": "None"}, "an object can be opened is False"),
    "waited": ({"causes": [], "count": 0}, "0 async frames"),
    "idle&condition": ({"broken": ["ok", None], "unknown": ["invalid_input", None], "error": None,
                        "url": "invalid_input", "stopped": False}, "a condition that cannot parse: ['ok', None]"),
    "name": ({"stopped": False, "name": None, "halves": None, "resume": None, "runs": False}, "the page stands still"),
    "thrown": ({"stopped": False, "reason": None, "value": None, "halves": None, "resume": None, "runs": False},
               "the page stands still"),
    "heap": ({"pages": [UNREAD] * 3, "last": False, "then": "command_outcome_unknown"},
             "the first page: command_outcome_unknown after 2.0 s"),
}


class PausingCases(unittest.TestCase):
    def test_every_case_passes_on_the_contract_and_fails_on_the_older_browser(self):
        self.assertEqual({case.page for case in cases.CASES}, set(CONTRACT))
        for case in cases.CASES:
            with self.subTest(case.page):
                browser, tab = CONTRACT[case.page], Held(CONTRACT[case.page])
                tab.case = case.page.split("&")[0]
                with mock.patch.object(cases, "Tab", lambda *_: self.taker(browser)), \
                        mock.patch.object(cases.time, "sleep"):
                    self.assertEqual(case.judge(case.look(tab)), [])
                self.assertEqual(browser.misfits, [])
                seen, problem = OLDER[case.page]
                self.assertIn(problem, "; ".join(case.judge(seen)))

    @staticmethod
    def taker(browser: Browser) -> Held:
        """The tab a case opens beside its own; opening one selects it."""
        tab = Held(browser, "6")
        tab.act("select_document", confirm_pause=True)
        return tab

    def test_every_case_stops_at_a_line_of_its_own(self):
        # Two of them stop at what they throw, and one in a module.
        marks = [case.page.split("&")[0] for case in cases.CASES
                 if case.page not in ("thrown", "untouched", "exports")]
        marks = sorted({*marks, "leave", "busy"})
        lines = PAGE_SCRIPT.split("\n")
        for mark in marks:
            with self.subTest(mark):
                self.assertTrue(lines[line(mark) - 1].endswith(f"// @{mark}"))
        self.assertEqual(len({line(mark) for mark in marks}), len(marks))
        self.assertEqual(LATE.split("\n")[line("exports", LATE) - 1], "  return space;  // @exports")

    def test_a_page_that_left_is_told_from_one_that_crashed(self):
        left = {"availability": "available", "document": False, "paused": False, "last_clear": "navigated",
                "loaded": True, "did": ["task", "pagehide", "visibilitychange", "unload"]}
        self.assertEqual(cases.judge_leave(left), [])
        self.assertEqual(cases.judge_leave({**left, "did": ["task", "pagehide", "unload"]}), [])
        self.assertEqual(cases.judge_leave({**left, "did": None}), [])
        self.assertEqual(cases.judge_leave({**left, "loaded": None}), [])
        self.assertEqual(cases.judge_leave({**left, "last_clear": "peer_lost", "loaded": False}),
                         ["last_clear is 'peer_lost', expected 'navigated'", "the next page did not load"])
        # What the browser before #799 did, and one that ends the stop too late for the task.
        for did in ([], ["task"], ["pagehide", "visibilitychange", "unload", "task"],
                    ["task", "task", "pagehide", "unload"]):
            self.assertEqual(len(cases.judge_leave({**left, "did": did})), 1, did)
        # A state nobody read is not a page that went.
        unread = {**left, "availability": "unknown", "document": True, "paused": None}
        self.assertEqual(len(cases.judge_leave(unread)), 3)

    def test_a_pause_that_still_waits_is_no_pause_taken_back(self):
        seen = {"waited": True, "beside": 0, "status": "ok", "resumed": False, "waits": False, "afterwards": 0,
                "reason": "breakpoint", "line": line("idle"), "rounds": "410"}
        self.assertEqual(cases.judge_taken_back(seen), [])
        # The answer alone proves nothing: V8 went on stopping the parent, and then the frame before its breakpoint.
        worse = {**seen, "afterwards": 40, "reason": "pause", "line": line("busy")}
        self.assertEqual(len(cases.judge_taken_back(worse)), 2)
        # The first build of 2026-12-23 stopped the parent while the pause waited.
        self.assertEqual(cases.judge_taken_back({**seen, "beside": 80}),
                         ["the parent's stops while it waited is 80, expected 0"])
        for rounds in ("3", "None"):
            self.assertEqual(len(cases.judge_taken_back({**seen, "rounds": rounds})), 1)

    def test_a_page_in_a_loop_takes_commands(self):
        browser = Loop()
        with mock.patch.object(cases.time, "sleep"):
            seen = cases.look_loop(Held(browser))
        self.assertEqual((cases.judge_loop(seen), browser.misfits), ([], []))
        # Commands that had waited for the end of the script.
        late = {**seen, "read": {**seen["read"], "renderer": "not_answering"}, "asked": ["ok", 5.1],
                "line": line("idle")}
        self.assertEqual(len(cases.judge_loop(late)), 3)
        unknown = {**seen, "placed": ["command_outcome_unknown", 2.0], "line": None, "resumed": None, "then": None}
        self.assertEqual(len(cases.judge_loop(unknown)), 4)

    def test_a_page_that_cannot_answer_is_said_to_be_one_at_once(self):
        read = {"seconds": 0.6, "availability": "available", "renderer": "not_answering", "document": True}
        self.assertEqual(cases.judge_unanswered({"reads": [read] * 3}), [])
        for worse in ({"seconds": 2.3}, {"renderer": None}, {"availability": "unknown", "document": False}):
            with self.subTest(worse):
                self.assertEqual(len(cases.judge_unanswered({"reads": [read, {**read, **worse}]})), 1)

    def test_a_lost_or_slow_console_is_named(self):
        kept = {"reads": 400, "slowest": 0.3, "lost": None, "finished": True, "then": "42"}
        self.assertEqual(cases.judge_listing(kept), [])
        self.assertEqual(cases.judge_listing({**kept, "slowest": 6.0, "lost": "gone", "then": "None"}), [
            "the Console was lost after 400 listings: gone", "a listing took 6.0 s", "6 * 7 is 'None', expected '42'"])
        self.assertEqual(cases.judge_removed({"status": "stale_target", "seconds": 0.1, "then": "42"}), [])
        self.assertEqual(len(cases.judge_removed({"status": "timed_out", "seconds": 7.0, "then": "None"})), 2)
        held = {"held": "HTTP 408", "listed": "connected", "seconds": 6.5, "free": True, "then": "42"}
        self.assertEqual(cases.judge_held(held), [])
        # The older browser gets no Stop, so it is waited for and keeps its connection.
        self.assertEqual(cases.judge_held({**held, "listed": None, "seconds": 20.6}),
                         ["the Console was busy after 20.6 s, with the page held"])
        self.assertEqual(len(cases.judge_held({"held": "HTTP 408", "listed": "lost", "seconds": 6.0, "free": None,
                                               "then": "None"})), 3)

    def test_console_values_say_what_they_are(self):
        texts = {source: wanted for source, wanted in cases.CONSOLE_TEXTS.items()}
        self.assertEqual(cases.judge_console({"texts": texts, "map": ["[[Entries]]", "[[Prototype]]"]}), [])
        old = {source: "Object" for source in texts}
        self.assertEqual(len(cases.judge_console({"texts": old, "map": ["[[Prototype]]"]})), len(texts) + 1)

    def test_a_requested_pause_is_recorded_as_one(self):
        def record(reason: str | None) -> dict:
            detail = {"detail": {"reason": reason, "frames": 3}} if reason else {}
            return {"debugger_observation": {"kind": "debugger_paused", **detail}}

        asked = [record("pause")] * pausing.PAUSES
        self.assertEqual(pausing.check_records(asked, pausing.PAUSES), [])
        self.assertEqual(pausing.check_records([*asked, record("debugger_statement")], 0), [
            f"0 of {pausing.PAUSES} requests stopped the selected document",
            "the stops are recorded as {'debugger_statement': 1, 'pause': 6}, expected only a requested pause"])
        self.assertEqual(pausing.check_records([], pausing.PAUSES), ["no debugger_paused record"])
        # The first build of 2026-12-23 called a stop in the other document a pause as well.
        self.assertEqual(pausing.check_records([record("pause")] * 2100, 0), [
            f"0 of {pausing.PAUSES} requests stopped the selected document",
            "2100 stops are recorded, and 0 were the selected document's"])
        # A record that was not decoded has no reason to judge.
        self.assertIn("{'None': 1}", pausing.check_records([record(None)], pausing.PAUSES)[0])

    def test_a_step_that_leaves_the_page_comes_back(self):
        steps = [["step", str(3 + index // 7)] for index in range(pausing.STEPS)]
        self.assertEqual(pausing.check_steps(steps, pausing.STEPS + 1), [])
        self.assertEqual(pausing.check_steps(steps[:6], 900), [
            f"6 of {pausing.STEPS} steps landed",
            "the page's rounds at the steps are ['3', '3', '3', '3', '3', '3'], expected more than one",
            "900 stops are recorded, expected 7"])
        elsewhere = [*steps[:-1], ["pause", None]]
        self.assertEqual(len(pausing.check_steps(elsewhere, pausing.STEPS + 1)), 2)

    def test_a_case_that_cannot_run_ends_no_other(self):
        from live_acceptance_tests.own_sessions import Quiet
        report = Quiet("offline")

        def broken() -> dict:
            raise OSError("no answer")

        cases.attempt(report, "#1", "broken", broken, cases.judge_many, "")
        cases.attempt(report, "#1", "not allowed", lambda: {"refused": "HTTP 403"}, cases.judge_leave, "")
        cases.attempt(report, "#1", "fine", lambda: {"total": 10000, "last": "9999"}, cases.judge_many, "whole")
        self.assertEqual([(each.status, each.detail) for each in report.lines],
                         [("FAIL", "OSError: no answer"), ("SKIP", "HTTP 403"), ("PASS", "whole")])
