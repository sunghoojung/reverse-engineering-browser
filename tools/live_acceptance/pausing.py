"""The pausing debugger, in a session that turned the experiment on (#576, #625).

A conditional breakpoint must stop its document only when its condition holds,
show the values it stopped at, step and resume. Then a page and a same-process
iframe that keeps the thread busy are selected in turn and a pause is requested: the
next JavaScript of that thread is as likely the other one's, which must run on until
the selected one stops. So must a step that runs off the end of the page's script.
Each stop must be recorded as the requested pause it is (reason 4), never as a
`debugger;` statement of the page (reason 5), and there is no record of any other.
What real pages did to the debugger and the Console follows in `pausing_cases`,
what the Console does with a page that is busy in `console_waits`, and what a stop
does to the other documents of its process in `shared_thread`.
"""

from __future__ import annotations

import subprocess
import time

from live_acceptance import console_waits, pausing_cases, pausing_page, shared_thread
from live_acceptance.evidence import Api, ApiError, StartError, wait_until
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document, locate
from live_acceptance.pausing_page import Debugger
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
PAUSES = 6
# Two or three rounds of the page's timer.
STEPS = 16


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/pausing/index.html", INDEX)
    fx.page("/pausing/child.html", CHILD)
    fx.script("/pausing/watched.js", SCRIPT)
    pausing_page.install(fx)
    console_waits.install(fx)
    shared_thread.install(fx)
    return fx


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


def pauses(api: Api, after: int) -> list[dict]:
    """The decoded `debugger_paused` records written after this moment."""
    return [event for event in api.events("debugger_paused") if int(event["monotonic_time_ns"]) > after]


def check_records(records: list[dict], landed: int) -> list[str]:
    """Every request stopped the selected document, and every record is a requested pause."""
    details = [(record.get("debugger_observation") or {}).get("detail") or {} for record in records]
    reasons = [detail.get("reason") for detail in details]
    problems = [] if landed == PAUSES else [f"{landed} of {PAUSES} requests stopped the selected document"]
    if not records:
        problems.append("no debugger_paused record")
    elif set(reasons) - {"pause"}:
        named = {str(reason): reasons.count(reason) for reason in sorted(set(reasons), key=str)}
        problems.append(f"the stops are recorded as {named}, expected only a requested pause")
    elif len(records) != landed:
        problems.append(f"{len(records)} stops are recorded, and {landed} were the selected document's")
    return problems


def check_steps(seen: list[list], recorded: int) -> list[str]:
    """Every step landed in the page, some of them in a later round of its timer, and nothing else stopped."""
    problems = [] if len(seen) == STEPS else [f"{len(seen)} of {STEPS} steps landed"]
    if {reason for reason, _ in seen} - {"step"}:
        problems.append(f"the steps landed for {sorted({str(reason) for reason, _ in seen})}")
    # Only the page has a variable `round`, so a stop anywhere else has none.
    rounds = [value for _, value in seen]
    if not all(str(value).isdigit() for value in rounds) or len(set(rounds)) < 2:
        problems.append(f"the page's rounds at the steps are {rounds}, expected more than one")
    # The pause before the first step is a stop as well.
    if recorded != len(seen) + 1:
        problems.append(f"{recorded} stops are recorded, expected {len(seen) + 1}")
    return problems


def check_requested(context: Context, api: Api, frame: str) -> None:
    """A requested pause belongs to the selected document, whichever of the two runs next."""
    case = f"pause with the {'busy iframe' if frame == 'child' else 'page beside a busy iframe'} selected"
    selected = document_of(api, frame)
    if selected is None:
        context.report.failed(ISSUE, case, f"the Console lists no {frame} document")
        return
    earlier = max((int(event["monotonic_time_ns"]) for event in api.events("debugger_paused")), default=0)
    debugger = Debugger(api, selected)
    debugger.act("select_document", confirm_pause=True)
    landed = 0
    for _ in range(PAUSES):
        debugger.act("pause", confirm_pause=True)
        stopped = debugger.paused(3)
        if stopped is not None:
            landed += 1
            debugger.act("resume", lease_id=stopped["lease_id"])
    debugger.act("release_document")
    time.sleep(2)
    records = pauses(api, earlier)
    problems = check_records(records, landed)
    # The stack a pause recorded is read like a request's.
    read = next((record["debugger_observation"].get("stack_read") for record in reversed(records)
                 if ((record.get("debugger_observation") or {}).get("detail") or {}).get("frames")), None)
    stack = api.get("/api/request-stack", **read) if read else {}
    if stack.get("status") != "recorded":
        problems.append(f"the stack of a pause reads {stack.get('status')}")
    context.report.check(ISSUE, case, problems, f"{landed} of {PAUSES} requests stopped it, {len(records)} stops are "
                                                "recorded as requested pauses, and their stack can be read")


def check_stepped(context: Context, api: Api) -> None:
    """Steps go on past the end of the page's script, where the busy iframe's is next."""
    case = "steps past the end of a script beside a busy iframe"
    selected = document_of(api, "top")
    if selected is None:
        context.report.failed(ISSUE, case, "the Console lists no top document")
        return
    earlier = max((int(event["monotonic_time_ns"]) for event in api.events("debugger_paused")), default=0)
    debugger, seen = Debugger(api, selected), []
    debugger.act("select_document", confirm_pause=True)
    debugger.act("pause", confirm_pause=True)
    stopped = debugger.paused(3)
    while stopped is not None and len(seen) < STEPS:
        lease = stopped["lease_id"]
        debugger.act("step_into", lease_id=lease)
        stopped = debugger.paused(3, other_than=lease)
        if stopped is not None:
            read = debugger.evaluate(stopped["lease_id"], "round")
            seen.append([stopped["reason"], (read.get("value") or {}).get("text")])
    debugger.act("release_document")
    time.sleep(2)
    context.report.check(ISSUE, case, check_steps(seen, len(pauses(api, earlier))),
                         f"{STEPS} steps landed in the page, over {len({value for _, value in seen})} rounds of its "
                         "timer, and nothing else was stopped")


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
            for frame in ("child", "top"):
                check_requested(context, launched.api, frame)
            check_stepped(context, launched.api)
            # Before the cases of the other file, the last of which cost an older browser the Console.
            console_waits.check(context.report, ISSUE, launched.api, fx)
            shared_thread.check(context.report, ISSUE, launched.api, fx)
            pausing_cases.check(context.report, ISSUE, launched.api, fx)
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, "pausing debugger", f"{type(error).__name__}: {error}")
        finally:
            launched.close()
