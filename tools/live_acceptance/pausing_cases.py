"""What real pages did to the pausing debugger and the Console before 2026-12-23.

A page that left while it was stopped crashed its process, one odd string held
the page stopped with nobody told, a large array hung the browser, and a listing
of the Console during a navigation hung the Console for the session. Values that
could not be read looked like values. Each case first looks, which gives plain
data, and then judges that data, so `check-live-acceptance-test.py` can judge the
answers an older browser gave.
"""

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
import time

from live_acceptance.evidence import Api, ApiError, wait_until
from live_acceptance.fixture import Fixture
from live_acceptance.pausing_page import AGAIN, LATE, Tab, document_at, line
from live_acceptance.report import Report

# A read of a page, a state or a listing that takes longer waited for something.
QUICK_SECONDS = 1.5
HEAP_BYTES = 256 * 65536
MANY = 10000
# The parent's timer comes every 20 ms, and the case takes eight seconds or more.
PARENT_ROUNDS = 100
SHOWN_HALF = "\ufffd"
# The page and the frame of a tab whose document is a child frame's.
IN_A_FRAME = ("parent.html", "child")


def text(row: dict | None) -> str:
    return str((row or {}).get("text"))


def unlike(what: str, found: object, wanted: object) -> list[str]:
    return [] if found == wanted else [f"{what} is {found!r}, expected {wanted!r}"]


# A page that goes while it is stopped ----------------------------------------------


@dataclass(frozen=True)
class Way:
    """One way out of a page. `script` runs in the stopped frame, `action` is the browser's own."""

    name: str
    script: str = ""
    action: str = ""
    # What has to load afterwards: the page itself, or another page by its beacon.
    reloads: bool = False
    then: str = ""
    child: bool = False
    # Whether the page can still say goodbye: a removed frame has nobody to send for it.
    heard: bool = True


def ways(fx: Fixture) -> list[Way]:
    other = f"{fx.cross_site_origin}/pausing/case.html?idle&other-site"
    return [
        Way("a reload by the page", "location.reload()", reloads=True),
        Way("a link within its site", "location.href = '/pausing/case.html?idle&same-site'",
            then="pausing:open:idle&same-site"),
        Way("a link to another site", f"location.href = '{other}'", then="pausing:open:idle&other-site"),
        # A page without a response, which the browser holds back in another way.
        Way("a page left for about:blank", "location.href = 'about:blank'"),
        Way("a removed frame", "frameElement.remove()", child=True, heard=False),
        Way("a reload of the frame's parent", "parent.location.reload()", reloads=True, child=True),
        Way("a reload by the browser", action="reload", reloads=True),
        Way("a closed tab", action="close_tab"),
    ]


def leave(api: Api, fx: Fixture, way: Way, number: int) -> dict:
    query = f"leave&{number}"
    tab = Tab(api, fx, query, *IN_A_FRAME if way.child else ())
    pause = tab.stop()
    then = f"pausing:open:{query}" if way.reloads else way.then
    loads = len(fx.beacons(then))
    tab.evaluate(pause["lease_id"], "globalThis.leaving = true")
    if way.action:
        try:
            api.post("/api/browser/actions", {"action": way.action})
        except ApiError as error:
            # These need the Accessibility permission of the app that runs reb-api.
            tab.ask("release_document")
            return {"refused": str(error)}
    else:
        tab.evaluate(pause["lease_id"], way.script)

    def ended() -> dict | None:
        state = tab.state()
        return state if state.get("availability") == "available" and state.get("document") is None else None

    state = wait_until(ended, 10, 0.2) or tab.state()
    loaded = bool(wait_until(lambda: len(fx.beacons(then)) > loads, 10, 0.2)) if then else None

    def said() -> list[str]:
        # A beacon can overtake the one before it, and the longest has all of it.
        return max(fx.beacons(f"pausing:goodbye:{query}"), key=len, default=[])

    if way.heard:
        wait_until(lambda: "unload" in said(), 5, 0.2)
    return {"availability": state.get("availability"), "document": bool(state.get("document")),
            "paused": state.get("paused"), "last_clear": state.get("last_clear"), "loaded": loaded,
            "did": said() if way.heard else None}


def judge_leave(seen: dict) -> list[str]:
    problems = unlike("availability", seen["availability"], "available")
    problems += unlike("the selection held", seen["document"], False) + unlike("paused", seen["paused"], False)
    # `peer_lost` is what a crashed page process reads as.
    problems += unlike("last_clear", seen["last_clear"], "navigated")
    if seen["loaded"] is False:
        problems.append("the next page did not load")
    if seen["did"] is not None:
        # A page nobody sees has no change of its visibility to tell of.
        did = [each for each in seen["did"] if each != "visibilitychange"]
        problems += unlike("what the page still did", did, ["task", "pagehide", "unload"])
    return problems


# Stops, large objects and values ----------------------------------------------------


def look_name(tab: Tab) -> dict:
    tab.break_at("name")
    pause = tab.paused() or {}
    frame = (pause.get("frames") or [{}])[0]
    resumed = tab.ask("resume", lease_id=pause["lease_id"])["status"] if pause else None
    for each in tab.state().get("breakpoints") or []:
        tab.ask("remove_breakpoint", breakpoint_id=each["breakpoint_id"])
    # The page can stop once more before its breakpoint is gone.
    again = tab.paused(1)
    if again:
        tab.ask("resume", lease_id=again["lease_id"])
    return {"stopped": bool(pause), "name": frame.get("function_name"),
            "halves": frame.get("function_name_lone_surrogates"), "resume": resumed, "runs": tab.runs()}


def judge_name(seen: dict) -> list[str]:
    if not seen["stopped"]:
        return [f"no pause was reported; the page {'runs' if seen['runs'] else 'stands still'}"]
    return (unlike("the function", seen["name"], f"f{SHOWN_HALF}n") + unlike("its count", seen["halves"], 1)
            + unlike("resume", seen["resume"], "ok") + unlike("the page runs", seen["runs"], True))


def look_thrown(tab: Tab) -> dict:
    tab.act("pause_on_exceptions", mode="all", confirm_pause=True)
    pause = tab.paused() or {}
    value = pause.get("exception") or {}
    tab.ask("pause_on_exceptions", mode="none", confirm_pause=True)
    resumed = tab.ask("resume", lease_id=pause["lease_id"])["status"] if pause else None
    return {"stopped": bool(pause), "reason": pause.get("reason"), "value": value.get("text"),
            "halves": value.get("lone_surrogates"), "resume": resumed, "runs": tab.runs()}


def judge_thrown(seen: dict) -> list[str]:
    if not seen["stopped"]:
        return [f"no pause was reported; the page {'runs' if seen['runs'] else 'stands still'}"]
    problems = unlike("reason", seen["reason"], "exception") + unlike("its count", seen["halves"], 1)
    if f"bad {SHOWN_HALF} text" not in str(seen["value"]):
        problems.append(f"the thrown value reads {seen['value']!r}")
    return problems + unlike("resume", seen["resume"], "ok") + unlike("the page runs", seen["runs"], True)


def look_heap(tab: Tab) -> dict:
    pause = tab.stop()
    lease = pause["lease_id"]
    view = tab.scopes(pause)["local"].get("view") or {}
    pages = [tab.rows(lease, str(view.get("object_id")), offset, limit=1024)
             for offset in (0, HEAP_BYTES // 2, HEAP_BYTES - 10)]
    state = tab.ask("evaluate_on_frame", lease_id=lease, call_frame_index=0, expression="view.length")
    return {"pages": [{key: page[key] for key in ("status", "seconds", "total", "count")} for page in pages],
            "last": str(HEAP_BYTES - 1) in pages[-1]["rows"], "then": state["status"]}


def judge_heap(seen: dict) -> list[str]:
    problems = []
    for name, page in zip(("the first page", "a page in the middle", "the last page"), seen["pages"], strict=True):
        if page["status"] != "ok" or page["seconds"] > QUICK_SECONDS:
            problems.append(f"{name}: {page['status']} after {page['seconds']} s")
        elif (page["total"] or 0) < HEAP_BYTES:
            problems.append(f"{name}: total {page['total']}, expected at least {HEAP_BYTES}")
    if not problems and not seen["last"]:
        problems.append("the last page does not hold the last byte")
    return problems + unlike("an evaluation afterwards", seen["then"], "ok")


def look_gone(tab: Tab) -> dict:
    pause = tab.stop()
    inner, outer = tab.scopes(pause).get("closure") or {}, tab.scopes(pause, 1).get("local") or {}
    return {"inside": inner.get("token") or inner.get("(status)"), "outside": outer.get("token")}


def judge_gone(seen: dict) -> list[str]:
    # A build of V8 that leaves the variable out of the closure's scope altogether is right as well.
    problems = [] if seen["inside"] is None else unlike("its kind inside", seen["inside"].get("kind"), "unavailable")
    if "tok-abc" not in text(seen["outside"]):
        problems.append(f"the frame that holds it reads {text(seen['outside'])}")
    return problems


def look_early(tab: Tab) -> dict:
    scopes = tab.scopes(tab.stop())
    rows = {**(scopes.get("block") or {}), **(scopes.get("local") or {})}
    return {"later": rows.get("later"), "before": rows.get("before")}


def judge_early(seen: dict) -> list[str]:
    return (unlike("the kind of a variable before its line", (seen["later"] or {}).get("kind"), "unavailable")
            + unlike("the variable before it", text(seen["before"]), "1"))


def look_odd(tab: Tab) -> dict:
    pause = tab.stop()
    rows = tab.scopes(pause).get("local") or {}
    ran = tab.evaluate(pause["lease_id"], "(globalThis.ran = 1, broken)")
    after = tab.evaluate(pause["lease_id"], "globalThis.ran")
    return {"plain": rows.get("plain"), "broken": rows.get("broken"), "status": ran["status"],
            "value": ran.get("value"), "ran": text(after.get("value"))}


def judge_odd(seen: dict) -> list[str]:
    problems = []
    if "seen" not in text(seen["plain"]):
        problems.append(f"the variable beside it reads {text(seen['plain'])}")
    for where in ("broken", "value"):
        row = seen[where] or {}
        if f"a{SHOWN_HALF}b" not in text(row) or row.get("lone_surrogates") != 1:
            problems.append(f"{where} reads {text(row)} with {row.get('lone_surrogates')} counted")
    return problems + unlike("an evaluation that ran", (seen["status"], seen["ran"]), ("ok", "1"))


def look_many(tab: Tab) -> dict:
    pause = tab.stop()
    listed = tab.scopes(pause)["local"].get("list") or {}
    page = tab.rows(pause["lease_id"], str(listed.get("object_id")), MANY - 5)
    return {"total": page["total"], "last": text(page["rows"].get(str(MANY - 1)))}


def judge_many(seen: dict) -> list[str]:
    problems = [] if (seen["total"] or 0) >= MANY else [f"total {seen['total']}, expected at least {MANY}"]
    return problems + unlike("the last element", seen["last"], str(MANY - 1))


def look_contents(tab: Tab) -> dict:
    pause = tab.stop()
    held = tab.scopes(pause)["local"]
    found = {}
    for name in ("map", "set", "settled", "holder"):
        page = tab.rows(pause["lease_id"], str((held.get(name) or {}).get("object_id")), 0)
        found[name] = {key: text(row) for key, row in page["rows"].items()}
    return found


def judge_contents(seen: dict) -> list[str]:
    problems = []
    for name, row, holds in (("map", "[[Entries]][1]", "b"), ("set", "[[Entries]][0]", "5"),
                             ("settled", "[[PromiseState]]", "fulfilled"), ("settled", "[[PromiseResult]]", "7"),
                             ("holder", "#secret", "held")):
        if holds not in seen[name].get(row, ""):
            problems.append(f"{name} has {seen[name].get(row)!r} as {row}, among {sorted(seen[name])[:6]}")
    return problems


def look_locals(tab: Tab) -> dict:
    # The innermost frame is the import, and the Wasm function that called it is below.
    rows = tab.scopes(tab.stop(), 1).get("local") or {}
    return {"rows": [[row.get("text"), row.get("wasm_type")] for row in rows.values()]}


def judge_locals(seen: dict) -> list[str]:
    return unlike("the locals", seen["rows"], [["41", "i32"], ["-3n", "i64"]])


def look_untouched(tab: Tab) -> dict:
    tab.act("pause_on_exceptions", mode="all", confirm_pause=True)
    pause = tab.paused()
    if pause is None:
        return {"stopped": False}
    scopes = tab.scopes(pause)
    rows = {**(scopes.get("block") or {}), **(scopes.get("local") or {})}
    opened = tab.rows(pause["lease_id"], str((rows.get("thrown") or {}).get("object_id")), 0)
    ran = tab.evaluate(pause["lease_id"], "ran")
    tab.ask("pause_on_exceptions", mode="none", confirm_pause=True)
    return {"stopped": True, "thrown": text(pause.get("exception")), "hidden": text(rows.get("hidden")),
            "behind": text(rows.get("behind")), "stored": text(rows.get("stored")), "stack": (opened["rows"].get("stack") or {}).get("kind"),
            "ran": text(ran.get("value"))}


def judge_untouched(seen: dict) -> list[str]:
    if not seen["stopped"]:
        return ["no pause was reported"]
    problems = unlike("how often the page's own code ran", seen["ran"], "0")
    for name, starts in (("thrown", "Error: kept\n    at "), ("hidden", "Error: [message not read]\n    at "),
                         ("behind", "Error [name not read]: kept\n    at "),
                         ("stored", "Error [name not read]: [message not read]\n    at ")):
        if not seen[name].startswith(starts):
            problems.append(f"{name} reads {seen[name][:60]!r}, expected {starts!r}")
    return problems + unlike("the kind of an Error's stack", seen["stack"], "accessor")


def look_exports(tab: Tab) -> dict:
    # The condition is one that only a module can have.
    tab.act("set_breakpoint", url=f"{tab.fx.origin}/pausing/late.js", line=line("exports", LATE), column=0,
            condition="typeof import.meta === 'object'", confirm_pause=True)
    pause = tab.paused()
    if pause is None:
        return {"stopped": False}
    space = (tab.scopes(pause).get("local") or {}).get("space") or {}
    rows = tab.rows(pause["lease_id"], str(space.get("object_id")), 0)["rows"]
    return {"stopped": True, "early": rows.get("early"), "later": rows.get("later")}


def judge_exports(seen: dict) -> list[str]:
    if not seen["stopped"]:
        return ["the breakpoint in the module was not met"]
    later = seen["later"] or {}
    problems = unlike("the export that ran", text(seen["early"]), "1")
    problems += unlike("the kind of the one that did not", later.get("kind"), "unavailable")
    return problems + ([] if "later is not defined" in text(later) else [f"its text is {text(later)!r}"])


def look_deep(tab: Tab) -> dict:
    pause = tab.stop()
    made = tab.evaluate(pause["lease_id"], "({deep: 1})").get("value") or {}
    opened = tab.rows(pause["lease_id"], str(made.get("object_id")), 0) if made.get("object_id") else {"rows": {}}
    return {"frames": pause.get("frames_recorded") or len(pause["frames"]), "object": bool(made.get("object_id")),
            "deep": text(opened["rows"].get("deep"))}


def judge_deep(seen: dict) -> list[str]:
    problems = [] if seen["frames"] > 300 else [f"{seen['frames']} frames, expected more than 300"]
    return problems + unlike("an object can be opened", seen["object"], True) + unlike("deep", seen["deep"], "1")


def look_waited(tab: Tab) -> dict:
    pause = tab.stop()
    return {"causes": [row.get("cause") for row in pause.get("async_stack") or []], "count": pause.get("async_frames")}


def judge_waited(seen: dict) -> list[str]:
    return [] if "await" in seen["causes"] else [f"{seen['count']} async frames with the causes {seen['causes']}"]


def look_condition(tab: Tab) -> dict:
    script = tab.script()
    place = {"line": line("idle"), "column": 0, "confirm_pause": True}
    broken = tab.ask("set_breakpoint", script_id=script, condition="rounds ===", **place)
    unknown = tab.ask("set_breakpoint", script_id=999999, **place)
    throws = tab.ask("set_breakpoint", script_id=script, condition="nowhere.x > 1", **place)
    time.sleep(1)
    listed = tab.state().get("breakpoints") or []
    named = next((row for row in listed
                  if row["breakpoint_id"] == (throws.get("breakpoint") or {}).get("breakpoint_id")), {})
    for row in listed:
        tab.ask("remove_breakpoint", breakpoint_id=row["breakpoint_id"])
    by_url = tab.ask("set_breakpoint", url=f"{tab.fx.origin}/pausing/cases.js", **place)
    return {"broken": [broken["status"], broken.get("reason")], "unknown": [unknown["status"], unknown.get("reason")],
            "error": named.get("condition_error"), "url": by_url["status"], "stopped": bool(tab.paused())}


def judge_condition(seen: dict) -> list[str]:
    problems = []
    if seen["broken"][0] != "invalid_input" or "SyntaxError" not in str(seen["broken"][1]):
        problems.append(f"a condition that cannot parse: {seen['broken']}")
    if seen["unknown"][0] != "invalid_input" or not seen["unknown"][1]:
        problems.append(f"a script that is not there: {seen['unknown']}")
    if "ReferenceError" not in str(seen["error"]):
        problems.append(f"a condition that throws has the error {seen['error']!r}")
    return problems + unlike("a breakpoint by URL", (seen["url"], seen["stopped"]), ("ok", True))


def look_let_go(tab: Tab) -> dict:
    tab.break_at("idle")
    stopped = bool(tab.paused())
    released = tab.ask("release_document")
    runs = tab.runs()
    tab.act("select_document", confirm_pause=True)
    # Another tab takes the debugger from this one.
    other = Tab(tab.api, tab.fx, "idle&taker")
    state = other.state()
    other.ask("release_document")
    return {"stopped": stopped, "resumed": released.get("resumed"), "runs": runs,
            "holds": (state.get("document") or {}).get("target_id") == other.target,
            "from": state.get("replaced_document") == tab.target}


def judge_let_go(seen: dict) -> list[str]:
    return (unlike("the page stopped", seen["stopped"], True)
            + unlike("resumed of a release while paused", seen["resumed"], True)
            + unlike("the page runs", seen["runs"], True) + unlike("the other page is selected", seen["holds"], True)
            + unlike("replaced_document names the first page", seen["from"], True))


def look_taken_back(tab: Tab) -> dict:
    """A pause that waits for a quiet frame, while its parent runs a timer that nothing stops."""
    def stops() -> int:
        # A record is there about a second after its stop.
        time.sleep(2)
        return len(tab.api.events("debugger_paused"))

    tab.ask("set_breakpoint", url=f"{tab.fx.origin}/pausing/cases.js", line=line("idle"), column=0,
            confirm_pause=True)
    before = stops()
    tab.act("pause", confirm_pause=True)
    waited, during = tab.state().get("pause_pending"), stops()
    answer = tab.ask("resume")
    waits, after = tab.state().get("pause_pending"), stops()
    later = stops()
    tab.fx.release("pausing:quiet")
    pause = tab.paused() or {}
    rounds = tab.evaluate(pause["lease_id"], "parent.rounds") if pause else {}
    return {"waited": waited, "beside": during - before, "status": answer["status"], "resumed": answer.get("resumed"),
            "waits": waits, "afterwards": later - after, "reason": pause.get("reason"),
            "line": (pause.get("frames") or [{}])[0].get("line"), "rounds": text(rounds.get("value"))}


def judge_taken_back(seen: dict) -> list[str]:
    problems = unlike("pause_pending after the pause", seen["waited"], True)
    problems += unlike("the parent's stops while it waited", seen["beside"], 0)
    problems += unlike("a resume without a lease", (seen["status"], seen["resumed"]), ("ok", False))
    problems += unlike("pause_pending afterwards", seen["waits"], False)
    problems += unlike("the parent's stops afterwards", seen["afterwards"], 0)
    if not seen["rounds"].isdigit() or int(seen["rounds"]) < PARENT_ROUNDS:
        problems.append(f"the parent's timer ran {seen['rounds']} times, so nothing busy was beside the pause")
    # A pause that still waited would stop the frame earlier, in the code that calls the function.
    return problems + unlike("the frame's first stop", (seen["reason"], seen["line"]), ("breakpoint", line("idle")))


@dataclass(frozen=True)
class Case:
    # The page's function, and with a `&` what else its address holds.
    page: str
    title: str
    look: Callable[[Tab], dict]
    judge: Callable[[dict], list[str]]
    passed: str
    # The document is a frame of `parent.html`.
    child: bool = False


# The three an older browser lost its page over come last.
CASES = [
    Case("gone", "a variable V8 kept no value for", look_gone, judge_gone, "read as not available"),
    Case("early", "a variable before its line", look_early, judge_early, "read as not available"),
    Case("odd", "a scope with one string that is no Unicode text", look_odd, judge_odd,
         "the rest of the scope is listed, the half counted, and the evaluation reads as one that ran"),
    Case("many", "an array of 10,000 elements", look_many, judge_many, "the real total and the last element"),
    Case("contents", "Map, Set, Promise and private fields", look_contents, judge_contents, "what they hold is listed"),
    Case("locals", "the locals of a WebAssembly function", look_locals, judge_locals,
         "each reads as its number with its type"),
    Case("untouched", "errors whose text is behind the page's own code", look_untouched, judge_untouched,
         "each text names the part it leaves out, and nothing of the page ran"),
    Case("exports", "a module stopped before its last export", look_exports, judge_exports,
         "the export says why it has no value, beside the one that has"),
    Case("deep", "a stack of 300 frames", look_deep, judge_deep, "an object opens in the innermost frame"),
    Case("waited", "a stop after an await", look_waited, judge_waited, "the async stack names the await"),
    Case("idle&condition", "conditions that cannot work, and a breakpoint by URL", look_condition, judge_condition,
         "each refusal says why, and the breakpoint by URL stopped"),
    Case("idle&let-go", "a release and a second selection", look_let_go, judge_let_go,
         "the release says that it let the page go on, and the state names the page that was replaced"),
    Case("idle&quiet", "a waiting pause that is taken back", look_taken_back, judge_taken_back,
         "its busy parent is never stopped, and the breakpoint still stops the frame", child=True),
    Case("name", "a stop in a function whose name is no Unicode text", look_name, judge_name,
         "the pause was reported, its half counted, and resume let the page go on"),
    Case("thrown", "a thrown value that is no Unicode text", look_thrown, judge_thrown,
         "the pause carries the value, and resume let the page go on"),
    Case("heap", "a view of a 16 MiB WebAssembly memory", look_heap, judge_heap,
         f"three pages of 1,024 rows, each under {QUICK_SECONDS} s, with the real total"),
]


# Questions to a page in the middle of something -------------------------------------


def begin(tab: Tab, what: str) -> None:
    """Lets the page go into its loop or its dialog."""
    tab.fx.release(f"pausing:{what}")
    if tab.fx.wait_beacons([f"pausing:holding:{what}"], 20):
        raise ApiError(200, "no_page", f"the page never began its {what}")
    time.sleep(0.5)


def read_state(tab: Tab) -> dict:
    started = time.monotonic()
    state = tab.state()
    return {"seconds": round(time.monotonic() - started, 2), "availability": state.get("availability"),
            "renderer": state.get("renderer"), "document": bool(state.get("document"))}


def look_loop(tab: Tab) -> dict:
    """Commands to a page in one script of six seconds, which V8 runs between two of its steps."""
    script = tab.script()
    begin(tab, "busy")
    read = read_state(tab)
    placed = tab.ask("set_breakpoint", script_id=script, line=line("idle"), column=0, confirm_pause=True)
    asked = tab.ask("pause", confirm_pause=True)
    pause = tab.paused() or {}
    resumed = tab.ask("resume", lease_id=pause["lease_id"])["status"] if pause else None
    then = tab.paused(other_than=pause.get("lease_id")) or {}
    return {"read": read, "placed": [placed["status"], placed["seconds"]], "asked": [asked["status"], asked["seconds"]],
            "line": (pause.get("frames") or [{}])[0].get("line"), "resumed": resumed, "then": then.get("reason")}


def judge_loop(seen: dict) -> list[str]:
    read = seen["read"]
    told = (read["availability"], read["renderer"], read["document"])
    problems = unlike("the state in the loop", told, ("available", "answering", True))
    for name, (status, seconds) in (("the state", ("ok", read["seconds"])), ("a breakpoint", seen["placed"]),
                                    ("a pause", seen["asked"])):
        if status != "ok" or seconds > QUICK_SECONDS:
            problems.append(f"{name} in the loop: {status} after {seconds} s")
    problems += unlike("the line it stopped at", seen["line"], line("busy")) + unlike("resume", seen["resumed"], "ok")
    return problems + unlike("the next stop, at the breakpoint", seen["then"], "breakpoint")


def look_unanswered(tab: Tab, what: str) -> dict:
    """The states read while the page's thread stands in a dialog, where no command reaches it."""
    begin(tab, what)
    return {"reads": [read_state(tab) for _ in range(3)]}


def judge_unanswered(seen: dict) -> list[str]:
    problems = []
    for number, read in enumerate(seen["reads"], 1):
        told = (read["availability"], read["renderer"], read["document"])
        if read["seconds"] > QUICK_SECONDS or told != ("available", "not_answering", True):
            problems.append(f"read {number}: {told} after {read['seconds']} s")
    return problems


class Console:
    def __init__(self, api: Api, target: str) -> None:
        self.api, self.target = api, target
        self.session = self.send(action="connect_live", binding_id=api.get("/api/native-console").get("binding_id"),
                                 confirm_live=True)["session_id"]

    def send(self, **body: object) -> dict:
        return self.api.post("/api/native-console/actions", {"target_id": self.target, **body})

    def runtime(self, **command: object) -> dict:
        return self.send(action="runtime", session_id=self.session, command=command).get("runtime") or {}

    def evaluate(self, source: str) -> dict:
        return self.runtime(operation="evaluate", source=source).get("value") or {}

    def stop(self) -> None:
        self.api.post("/api/native-console/actions", {"action": "stop", "session_id": self.session})


def look_listing(api: Api, fx: Fixture) -> dict:
    """Lists the documents without a break while a page opens itself again and again."""
    api.open_url(fx.origin + "/pausing/again.html?1")
    reads, slowest, lost, deadline = 0, 0.0, None, time.monotonic() + 90
    while not fx.beacons("pausing:again") and lost is None and time.monotonic() < deadline:
        started = time.monotonic()
        listing = api.get("/api/native-console")
        reads, slowest = reads + 1, max(slowest, time.monotonic() - started)
        if not listing.get("live_available"):
            lost = str(listing.get("message") or listing.get("binding_state"))
    seen = {"reads": reads, "slowest": round(slowest, 2), "lost": lost, "finished": bool(fx.beacons("pausing:again"))}
    try:
        target = document_at(api, f"/pausing/again.html?{AGAIN}")
        console = Console(api, str(target))
        seen["then"] = text(console.evaluate("6 * 7"))
        console.stop()
    except ApiError as error:
        seen["then"] = str(error)
    return seen


def judge_listing(seen: dict) -> list[str]:
    problems = [f"the Console was lost after {seen['reads']} listings: {seen['lost']}"] if seen["lost"] else []
    if seen["slowest"] > QUICK_SECONDS:
        problems.append(f"a listing took {seen['slowest']} s")
    return problems + unlike("the page finished", seen["finished"], True) + unlike("6 * 7", seen["then"], "42")


def look_removed(api: Api, fx: Fixture) -> dict:
    """A command that removes its own document must end, and the Console go on."""
    api.open_url(fx.origin + "/pausing/parent.html?idle&removed")
    fx.wait_beacons(["pausing:open:idle&removed"], 60)
    child = Console(api, str(document_at(api, "/pausing/case.html?idle&removed", "child")))
    started = time.monotonic()
    try:
        answer = child.send(action="evaluate", session_id=child.session, source="frameElement.remove(); 1")
        status = answer.get("status")
    except ApiError as error:
        status = str(error)
    seen = {"status": status, "seconds": round(time.monotonic() - started, 2)}
    try:
        child.stop()
        parent = Console(api, str(document_at(api, "/pausing/parent.html?idle&removed")))
        seen["then"] = text(parent.evaluate("6 * 7"))
        parent.stop()
    except ApiError as error:
        seen["then"] = str(error)
    return seen


def judge_removed(seen: dict) -> list[str]:
    problems = [] if seen["seconds"] < 5 else [f"the command took {seen['seconds']} s: {seen['status']}"]
    return problems + unlike("6 * 7 in its parent", seen["then"], "42")


def look_held(api: Api, fx: Fixture) -> dict:
    """Disconnect, which clears the Console in its page, while a request of the page holds that page's thread."""
    api.open_url(fx.origin + "/pausing/case.html?idle&held")
    fx.wait_beacons(["pausing:open:idle&held"], 60)
    target = str(document_at(api, "/pausing/case.html?idle&held"))
    console = Console(api, target)
    console.evaluate("6 * 7")
    fx.release("pausing:held")
    fx.wait_beacons(["pausing:holding:held"], 20)
    time.sleep(0.5)

    def disconnect() -> str:
        try:
            console.stop()
        except ApiError as error:
            return f"HTTP {error.status}"
        return "ok"

    seen = {"held": disconnect()}
    started = time.monotonic()
    listed = wait_until(lambda: (state := api.get("/api/native-console")) and not state.get("busy") and state, 20, 0.5)
    seen |= {"listed": (listed or {}).get("binding_state"), "seconds": round(time.monotonic() - started, 1)}
    fx.release("pausing:free")
    seen["free"] = wait_until(lambda: disconnect() == "ok", 20, 0.5)
    again = Console(api, target)
    seen["then"] = text(again.evaluate("6 * 7"))
    again.stop()
    return seen


def judge_held(seen: dict) -> list[str]:
    # `ok` would mean that the page was never held.
    problems = unlike("Disconnect while the page is held", seen["held"], "HTTP 408")
    if seen["listed"] != "connected":
        problems.append(f"the Console was {seen['listed'] or 'busy'} after {seen['seconds']} s, with the page held")
    return problems + unlike("Disconnect afterwards", seen["free"], True) + unlike("6 * 7", seen["then"], "42")


CONSOLE_TEXTS = {"new Map([['a', 1]])": "Map(1)", "new Set([5])": "Set(1)", "/ab/g": "/ab/g",
                 "new TypeError('tt')": "TypeError: tt"}


def look_console(api: Api, fx: Fixture) -> dict:
    api.open_url(fx.origin + "/pausing/case.html?idle&values")
    fx.wait_beacons(["pausing:open:idle&values"], 60)
    console = Console(api, str(document_at(api, "/pausing/case.html?idle&values")))
    values = {source: console.evaluate(source) for source in CONSOLE_TEXTS}
    opened = console.runtime(operation="inspect", handle=values["new Map([['a', 1]])"].get("handle"), offset=0)
    console.stop()
    return {"texts": {source: text(value) for source, value in values.items()},
            "map": [row.get("name") for row in opened.get("properties") or []]}


def judge_console(seen: dict) -> list[str]:
    problems = [problem for source, wanted in CONSOLE_TEXTS.items()
                for problem in unlike(source, seen["texts"].get(source), wanted)]
    return problems + ([] if "[[Entries]]" in seen["map"] else [f"a Map opens as {seen['map']}"])


# Running them ------------------------------------------------------------------------


def attempt(report: Report, issue: str, title: str, look: Callable[[], dict],
            judge: Callable[[dict], list[str]], passed: str) -> None:
    """One case, whose failure to run is its own and ends no other."""
    try:
        seen = look()
    except (ApiError, OSError) as error:
        report.failed(issue, title, f"{type(error).__name__}: {error}")
        return
    if "refused" in seen:
        report.skipped(issue, title, seen["refused"])
        return
    report.check(issue, title, judge(seen), passed)


def on_a_tab(api: Api, fx: Fixture, page: str, look: Callable[[Tab], dict], child: bool = False) -> dict:
    tab = Tab(api, fx, page, *IN_A_FRAME if child else ())
    try:
        return look(tab)
    finally:
        tab.ask("release_document")


def check(report: Report, issue: str, api: Api, fx: Fixture) -> None:
    attempt(report, issue, "Console values", lambda: look_console(api, fx), judge_console,
            "each says what it is, and a Map opens to its entries")
    for case in CASES:
        attempt(report, issue, case.title, lambda case=case: on_a_tab(api, fx, case.page, case.look, case.child),
                case.judge, case.passed)
    for number, way in enumerate(ways(fx), 1):
        attempt(report, issue, f"{way.name} while paused", lambda way=way, number=number: leave(api, fx, way, number),
                judge_leave, "the page ended its task, said its goodbyes and went, and nothing of it is held")
    attempt(report, issue, "commands in the middle of a six second loop",
            lambda: on_a_tab(api, fx, "idle&busy", look_loop), judge_loop,
            "each answered at once, the pause stopped the loop itself, and the breakpoint was met after it")
    # Only a person or an action with Accessibility can close the dialog, so little comes after it.
    attempt(report, issue, "the state of a page behind a dialog",
            lambda: on_a_tab(api, fx, "idle&dialog", lambda tab: look_unanswered(tab, "dialog")), judge_unanswered,
            "it says at once that the page does not answer, and keeps its selection")
    try:
        api.post("/api/browser/actions", {"action": "answer_dialog", "accept": True})
    except ApiError:
        pass
    # Last: the old fault took the Console, which names every document here, from the whole session.
    attempt(report, issue, "listing the Console while a page navigates", lambda: look_listing(api, fx), judge_listing,
            f"every listing answered while a page opened itself {AGAIN} times, and a command ran afterwards")
    attempt(report, issue, "a command that removes its own frame", lambda: look_removed(api, fx), judge_removed,
            "it ended, and the Console went on in the parent")
    attempt(report, issue, "a Console whose page does not answer", lambda: look_held(api, fx), judge_held,
            "the browser answered for the page and listed again, and Disconnect worked once the page was free")
