"""The pausing debugger, in a session that turned the experiment on (#576, #625).

A conditional breakpoint must stop its document only when its condition holds,
show the values it stopped at, step and resume. Then a same-process iframe that
keeps running is selected and a pause is requested: the next JavaScript of that
thread is as likely the parent's, and that stop must be recorded as the requested
pause it is (reason 4), never as a `debugger;` statement of the page (reason 5).
"""

from __future__ import annotations

import subprocess
import time

from live_acceptance.evidence import Api, ApiError, StartError, wait_until
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document, locate
from live_acceptance.stored import Context

ISSUE = "#434"
NAME = "pausing"
FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture", "--native-debugger"]
STOP_AT = 7
SCRIPT = f"""globalThis.stopped = [];
function watched(value) {{
  const doubled = value * 2;
  globalThis.last = doubled;
  return doubled;
}}
let round = 0;
setInterval(() => {{ watched(round++ % {STOP_AT + 3}); }}, 40);
"""
INDEX = document("pausing debugger", """<script src="/pausing/watched.js"></script>
<iframe src="/pausing/child.html"></iframe>
<script>REB.beacon('pausing:ready');</script>""")
CHILD = document("pausing child", """<script>
let busy = 0;
setInterval(() => { const until = performance.now() + 5; while (performance.now() < until) busy++; }, 10);
REB.beacon('pausing:child');
</script>""")
PAUSE_REASONS = {1: "breakpoint", 2: "exception", 3: "step", 4: "pause", 5: "debugger statement",
                 6: "other"}
LAYOUT_TAIL = 80


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/pausing/index.html", INDEX)
    fx.page("/pausing/child.html", CHILD)
    fx.script("/pausing/watched.js", SCRIPT)
    return fx


class Debugger:
    def __init__(self, api: Api, target: str) -> None:
        self.api, self.target = api, target

    def act(self, action: str, **fields: object) -> dict:
        answer = self.api.post("/api/native-debugger/actions", {"action": action, "target_id": self.target, **fields})
        if answer.get("status") != "ok":
            raise ApiError(200, str(answer.get("status")), f"{action} was refused")
        return answer

    def state(self) -> dict:
        return self.api.get("/api/native-debugger")

    def paused(self, seconds: float = 10, other_than: str | None = None) -> dict | None:
        def stop() -> dict | None:
            pause = self.state().get("pause")
            return pause if pause and pause.get("lease_id") != other_than else None
        return wait_until(stop, seconds, 0.1)


def document_of(api: Api, kind: str) -> str | None:
    frames = (api.get("/api/native-debugger").get("threads") or {}).get("frames") or []
    return next((frame["target_id"] for frame in frames if frame.get("frame") == kind
                 and "/pausing/" in str(frame.get("label")) + str(frame.get("origin"))), None) or next(
                     (frame["target_id"] for frame in frames if frame.get("frame") == kind), None)


def script_id(api: Api) -> int | None:
    length = str(len(SCRIPT.encode()))
    for event in api.events("script_compiled"):
        record = event.get("compiled_script") or {}
        if record.get("origin") == "fetched" and record.get("source_length") == length:
            return int(record["script_id"])
    return None


def local_values(debugger: Debugger, pause: dict) -> dict[str, str]:
    found = {}
    for scope in pause["frames"][0]["scopes"]:
        if scope["type"] in ("local", "block"):
            answer = debugger.act("get_properties", lease_id=pause["lease_id"], object_id=scope["object_id"], offset=0)
            for item in (answer.get("properties") or {}).get("items") or []:
                found[str(item.get("name"))] = str(item.get("value") if "value" in item else item)
    return found


def check_breakpoint(context: Context, api: Api) -> None:
    top, script = document_of(api, "top"), script_id(api)
    if top is None or script is None:
        context.report.failed(ISSUE, "conditional breakpoint", f"document {top}, script {script}")
        return
    debugger = Debugger(api, top)
    problems = []
    debugger.act("select_document", confirm_pause=True)
    line, _ = locate(SCRIPT, "globalThis.last")
    answer = debugger.act("set_breakpoint", script_id=script, line=line, column=0,
                          condition=f"value === {STOP_AT}", confirm_pause=True)
    breakpoint_id = (answer.get("breakpoint") or {}).get("breakpoint_id")
    pause = debugger.paused()
    if pause is None:
        context.report.failed(ISSUE, "conditional breakpoint", f"never stopped: {answer.get('breakpoint')}")
        debugger.act("release_document")
        return
    frame = pause["frames"][0]
    if (pause["reason"], frame["function_name"], frame["line"]) != ("breakpoint", "watched", line):
        problems.append(f"stopped for {pause['reason']} in {frame['function_name']}:{frame['line']}")
    values = local_values(debugger, pause)
    if str(STOP_AT) not in values.get("value", "") or str(STOP_AT * 2) not in values.get("doubled", ""):
        problems.append(f"the scopes hold {values}")
    read = debugger.act("evaluate_on_frame", lease_id=pause["lease_id"], call_frame_index=0, expression="value + 1")
    if str(STOP_AT + 1) not in str(read.get("value")):
        problems.append(f"value + 1 evaluated to {read.get('value')}")
    debugger.act("step_over", lease_id=pause["lease_id"])
    stepped = debugger.paused(other_than=pause["lease_id"])
    if stepped is None or stepped["reason"] != "step" or stepped["frames"][0]["line"] != line + 1:
        problems.append(f"step over landed at {stepped and (stepped['reason'], stepped['frames'][0]['line'])}")
    if stepped is not None:
        debugger.act("remove_breakpoint", breakpoint_id=breakpoint_id)
        debugger.act("resume", lease_id=stepped["lease_id"])
        time.sleep(1)
        if debugger.state().get("paused"):
            problems.append("the page is still paused after resume")
    debugger.act("release_document")
    context.report.check(ISSUE, "conditional breakpoint", problems,
                         f"stopped at line {line} only with value {STOP_AT}, read its scopes, stepped and resumed")


def pauses(api: Api, after: int) -> list[int]:
    return [bytes.fromhex(event["payload"])[LAYOUT_TAIL] for event in api.events("debugger_paused")
            if int(event["monotonic_time_ns"]) > after]


def check_requested(context: Context, api: Api) -> None:
    child = document_of(api, "child")
    if child is None:
        context.report.failed(ISSUE, "pause with a busy iframe selected", "the iframe is not a Console document")
        return
    earlier = max((int(event["monotonic_time_ns"]) for event in api.events("debugger_paused")), default=0)
    debugger = Debugger(api, child)
    debugger.act("select_document", confirm_pause=True)
    # Each request lands at whichever of the two documents runs next, so ask a few times.
    for _ in range(6):
        debugger.act("pause", confirm_pause=True)
        landed = debugger.paused(1.5)
        if landed is not None:
            debugger.act("resume", lease_id=landed["lease_id"])
    debugger.act("release_document")
    time.sleep(2)
    reasons = pauses(api, earlier)
    named = {PAUSE_REASONS.get(reason, reason): reasons.count(reason) for reason in sorted(set(reasons))}
    problems = [] if reasons else ["no debugger_paused record after six requests"]
    if set(reasons) - {4}:
        problems.append(f"the stops are recorded as {named}, expected only a requested pause")
    context.report.check(ISSUE, "pause with a busy iframe selected", problems,
                         f"{len(reasons)} stops, each recorded as a requested pause")


def run(context: Context) -> None:
    with fixture().start() as fx:
        try:
            launched = context.start("session", fx, "/pausing/index.html", FLAGS)
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            context.report.failed(ISSUE, "session start", str(error))
            return
        try:
            missing = fx.wait_beacons(["pausing:ready", "pausing:child"], 60)
            if missing:
                context.report.failed(ISSUE, "debugger page", f"no answer from {sorted(missing)}")
                return
            wait_until(lambda: script_id(launched.api) and document_of(launched.api, "child"), 20)
            check_breakpoint(context, launched.api)
            check_requested(context, launched.api)
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, "pausing debugger", f"{type(error).__name__}: {error}")
        finally:
            launched.close()
