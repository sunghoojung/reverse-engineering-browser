"""A Console command to a page whose own script keeps its thread.

The command waits for as long as the page is busy and then runs once. While it
waits, Stop ends it at once, and so does the page going elsewhere, and then it
never runs, which is looked at after the page is free. A dialog of the page holds
it as well, and the Console's state names that one. The first build of 2026-12-23
threw such a command away after half a second. Each case first looks,
which gives plain data, and then judges that data, as in `pausing_cases`.
"""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import time

from live_acceptance.evidence import Api, ApiError, wait_until
from live_acceptance.fixture import Fixture, html_response
from live_acceptance.pages import document
from live_acceptance.pausing_cases import QUICK_SECONDS, Console, attempt, text, unlike
from live_acceptance.pausing_page import document_at
from live_acceptance.report import Report

HOLD_MS = 3000
# The command is sent this long after the page began to be busy.
LATER = 0.3
# A command has waited this long when it is stopped or its page goes elsewhere:
# past the half second after which the older browser threw it away.
WAITED = 1.0
# The state of the Console names a dialog that holds a command within this long.
NAMED_SECONDS = 5.0
NEVER_BEGAN = "Stopped before it began; nothing ran"
GONE = "Document changed before the command began; nothing ran"

PAGE = document("console waits", """<script>
const ran = [];
const times = name => ran.filter(each => each === name).length;
async function hold(name, milliseconds) {
  await REB.beacon('waits:holding:' + name);
  for (const end = performance.now() + milliseconds; performance.now() < end;);
  REB.beacon('waits:free:' + name);
}
REB.beacon('waits:open:' + location.search.slice(1));
</script>""")


def parent_page(cross_origin: str) -> str:
    """Sends its child, a document of another site and so of another process, elsewhere while that is busy."""
    return document("console waits parent", f"""<iframe src="{cross_origin}/pausing/waits.html?child"></iframe>
<script>
REB.wait('waits:leave', 200).then(() => {{ document.querySelector('iframe').src = '/pausing/waits.html?next'; }});
</script>""")


def install(fx: Fixture) -> None:
    fx.page("/pausing/waits.html", PAGE)
    # The other origin has its port only once the fixture runs.
    fx.route("/pausing/waits-parent.html", lambda _r: html_response(parent_page(fx.cross_site_origin)))


def opened(api: Api, fx: Fixture, page: str, query: str, frame: str = "top") -> Console:
    api.open_url(f"{fx.origin}/pausing/{page}")
    if fx.wait_beacons([f"waits:open:{query}"], 60):
        raise ApiError(200, "no_page", f"the page of {query} never loaded")
    return Console(api, str(document_at(api, f"/pausing/waits.html?{query}", frame)))


def begin(console: Console, fx: Fixture, name: str) -> None:
    """The page's own script keeps its thread from now on."""
    console.evaluate(f"hold('{name}', {HOLD_MS}); 1")
    if fx.wait_beacons([f"waits:holding:{name}"], 20):
        raise ApiError(200, "no_page", f"the page never began to be busy for {name}")
    time.sleep(LATER)


def freed(fx: Fixture, name: str) -> bool:
    return not fx.wait_beacons([f"waits:free:{name}"], 20)


def times(console: Console, name: str) -> str:
    return text(console.evaluate(f"times('{name}')"))


def answered(send) -> dict:
    started = time.monotonic()
    try:
        answer = send()
    except ApiError as error:
        answer = {"status": f"HTTP {error.status}", "text": str(error)}
    return {"status": answer.get("status"), "text": text(answer), "seconds": round(time.monotonic() - started, 2)}


def look_once(console: Console, fx: Fixture, action: str) -> dict:
    name = f"once-{action}"
    source = f"ran.push('{name}'); times('{name}')"
    begin(console, fx, name)
    if action == "evaluate":
        seen = answered(lambda: console.send(action="evaluate", session_id=console.session, source=source))
    else:
        def send() -> dict:
            answer = console.send(action="runtime", session_id=console.session,
                                  command={"operation": "evaluate", "source": source})
            runtime = answer.get("runtime") or answer
            return {"status": runtime.get("status"), "text": text(runtime.get("value") or runtime)}
        seen = answered(send)
    seen["freed"] = freed(fx, name)
    return {**seen, "times": times(console, name)}


def judge_once(seen: dict) -> list[str]:
    # A quicker answer would mean that the page was not busy, and prove nothing.
    problems = unlike("the command", (seen["status"], seen["text"]), ("ok", "1"))
    if not HOLD_MS / 1000 - LATER - 1 < seen["seconds"] < HOLD_MS / 1000 + QUICK_SECONDS:
        problems.append(f"it was answered after {seen['seconds']} s, with the page busy for {HOLD_MS / 1000} s")
    return problems + unlike("the page became free", seen["freed"], True) + unlike(
        "the times it ran", seen["times"], "1")


def look_stopped(console: Console, fx: Fixture) -> dict:
    begin(console, fx, "stopped")
    with ThreadPoolExecutor(1) as other:
        waiting = other.submit(answered, lambda: console.send(
            action="evaluate", session_id=console.session, source="ran.push('stopped'); 1"))
        wait_until(lambda: console.api.get("/api/native-console").get("command"), 5, 0.05)
        time.sleep(WAITED)
        started = time.monotonic()
        console.api.post("/api/native-console/actions", {"action": "interrupt", "session_id": console.session})
        seen = waiting.result(30)
    seen["seconds"] = round(time.monotonic() - started, 2)
    seen["still_busy"] = not fx.beacons("waits:free:stopped")
    seen["freed"] = freed(fx, "stopped")
    return {**seen, "times": times(console, "stopped")}


def judge_stopped(seen: dict) -> list[str]:
    problems = unlike("the command", (seen["status"], seen["text"]), ("stopped", NEVER_BEGAN))
    if seen["seconds"] > QUICK_SECONDS or not seen["still_busy"]:
        problems.append(f"it was answered {seen['seconds']} s after Stop, "
                        f"with the page {'still busy' if seen['still_busy'] else 'free again'}")
    return problems + unlike("the page became free", seen["freed"], True) + unlike(
        "the times it ran once the page was free", seen["times"], "0")


def look_dialog(console: Console, fx: Fixture) -> dict:
    api = console.api
    try:
        # Without the Accessibility permission nothing could answer the dialog again.
        api.get("/api/browser/tabs")
    except ApiError as error:
        return {"refused": str(error)}
    console.evaluate("setTimeout(() => { REB.beacon('waits:asks'); if (confirm('go?')) ran.push('yes'); }, 50); 1")
    if fx.wait_beacons(["waits:asks"], 20):
        raise ApiError(200, "no_page", "the page never opened its dialog")
    with ThreadPoolExecutor(1) as other:
        waiting = other.submit(answered, lambda: console.send(
            action="evaluate", session_id=console.session, source="times('yes')"))

        def named() -> dict | None:
            state = api.get("/api/native-console")
            return state if state.get("command") and state.get("dialog") else None

        try:
            state = wait_until(named, NAMED_SECONDS, 0.05) or {}
            time.sleep(WAITED)
        finally:
            # The command waits for as long as the dialog is open.
            api.post("/api/browser/actions", {"action": "answer_dialog", "accept": True})
        seen = waiting.result(30)
    return {**seen, "dialog": (state.get("dialog") or {}).get("kind"), "message": state.get("message", "")}


def judge_dialog(seen: dict) -> list[str]:
    problems = unlike("the dialog of the Console's state", seen["dialog"], "confirm")
    if seen["dialog"] and "answer_dialog" not in seen["message"]:
        problems.append(f"it does not say what to do: {seen['message']}")
    return problems + unlike("the command", (seen["status"], seen["text"]), ("ok", "1"))


def look_gone(api: Api, fx: Fixture) -> dict:
    child = opened(api, fx, "waits-parent.html", "child", "child")
    begin(child, fx, "gone")
    with ThreadPoolExecutor(1) as other:
        waiting = other.submit(answered, lambda: child.send(
            action="evaluate", session_id=child.session, source="REB.beacon('waits:ran:gone'); 1"))
        time.sleep(WAITED)
        fx.release("waits:leave")
        seen = waiting.result(30)
    # Past the time at which the old document would have been free.
    time.sleep(HOLD_MS / 1000)
    seen["ran"] = len(fx.beacons("waits:ran:gone"))
    child.stop()
    parent = Console(api, str(document_at(api, "/pausing/waits-parent.html")))
    seen["then"] = text(parent.evaluate("6 * 7"))
    parent.stop()
    return seen


def judge_gone(seen: dict) -> list[str]:
    problems = unlike("the command", seen["status"], "stale_target")
    if GONE not in seen["text"]:
        problems.append(f"it does not say that nothing ran: {seen['text']}")
    return problems + unlike("the times it ran", seen["ran"], 0) + unlike("6 * 7 in the parent", seen["then"], "42")


def check(report: Report, issue: str, api: Api, fx: Fixture) -> None:
    kept: list[Console] = []

    def console() -> Console:
        if not kept:
            kept.append(opened(api, fx, "waits.html?top", "top"))
        return kept[0]

    for action in ("evaluate", "runtime"):
        attempt(report, issue, f"{action} on a page busy for {HOLD_MS // 1000} s",
                lambda action=action: look_once(console(), fx, action), judge_once,
                "it waited for the page, ran once and gave its own answer")
    attempt(report, issue, "Stop of a command that waits for a busy page", lambda: look_stopped(console(), fx),
            judge_stopped, "it was answered at once and never ran, not even after the page was free")
    attempt(report, issue, "a command that waits behind a dialog", lambda: look_dialog(console(), fx), judge_dialog,
            "the Console's state named the dialog, and the command ran once that was answered")
    for each in kept:
        try:
            each.stop()
        except ApiError as error:
            report.failed(issue, "Disconnect after the busy page", str(error))
    attempt(report, issue, "a busy page that goes elsewhere while a command waits", lambda: look_gone(api, fx),
            judge_gone, "the command is told so and never ran, and the Console went on in the parent")
