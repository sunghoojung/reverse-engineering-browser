"""How a session ends: every stream says so, whoever ended it.

One session for each way that a page or a session ends: Brave quit by its user,
Ctrl-C in the launcher's terminal, Brave stopped by SIGTERM, the session's own
time limit with Brave left running, a closed tab, a page left for another site,
and a page process killed with SIGKILL. Each has one page and a frame of another
site. Each stream must leave its `capture_stream_end` record with the reason that
fits, and the numbers in it must add up. The page reads its cookies nine times:
the count of the ninth read stays in the page process until something asks for
it. Whoever ends that process in an orderly way must ask first, so all nine are
counted. A killed process cannot be asked, and a named gap must say that its last
count is lost.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass
import json
import os
import re
import signal
import subprocess
import time

from live_acceptance.evidence import ApiError, StartError, wait_until
from live_acceptance.fixture import Fixture, bytes_response, text_response
from live_acceptance.pages import document
from live_acceptance.stored import Context, Ended, Launched, StreamEnd, alive, decode_stream_end

ISSUE = "#629"
NAME = "ends"
FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture"]
# The shortest limit a session start accepts.
LIMIT_SECONDS = 60
FLUSH = re.compile(r"^REB_TRANSPORT_FLUSH .*?spill_dropped=(\d+) after_close=(\d+)", re.MULTILINE)
UNPROVEN_END = ("browser_end_missing", "burned_numbers_unverified")

# The count of the last one is held: records have the first, second, fourth and
# eighth read (protocol/native-network-v3.md, Script cookie access).
COOKIE_READS = 9
TITLE = "session ends"
OTHER = "/ends/other.html"
READS_UNWRITTEN = "native_script_cookie_reads_unwritten"
# What a page process says it still held when it ended
# (protocol/native-stream-end-v1.md, The last counts).
HELD_GAPS = {READS_UNWRITTEN, "native_vm_step_counts_unwritten", "native_gap_reasons_unwritten"}
# A page that was left stays in the back/forward cache first, 21 s when it was measured.
PAGE_GONE_SECONDS = 60
WORK = """<script>
REB.run('ends:%s', async () => {
  for (let index = 0; index < 5; index++) await (await fetch('/ends/data?of=%s&n=' + index)).text();
  return new Function('return ' + navigator.hardwareConcurrency)();
});
</script>"""
READS = f"""<script>
document.cookie = 'ends=1';
for (let index = 0; index < {COOKIE_READS}; index++) document.cookie;
</script>"""
# The page itself goes to another site, so nothing here needs Accessibility.
LEAVES = "?leaves"
LEAVE = "<script>if (location.search === %s) setTimeout(() => { location.href = %s; }, 5000);</script>"


def fixture() -> Fixture:
    fx = Fixture()
    fx.route("/ends/index.html", lambda _r: bytes_response(document(
        TITLE, READS + WORK % ("page", "page") + LEAVE % (json.dumps(LEAVES), json.dumps(fx.cross_site_origin + OTHER))
        + f"\n<iframe src={json.dumps(fx.cross_site_origin + '/ends/frame.html')}>"
        "</iframe>").encode(), "text/html; charset=utf-8"))
    fx.page("/ends/frame.html", document("session ends frame", WORK % ("frame", "frame")))
    fx.page(OTHER, document("another page", "<script>REB.beacon('ends:other', true);</script>"))
    fx.route("/ends/data", lambda _r: text_response("data", "text/plain"))
    return fx


def quit_browser(pid: int) -> str | None:
    """Ask one browser process to quit, as its Quit menu item does. Returns why it could not."""
    script = ("ObjC.import('AppKit'); const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier("
              f"{pid}); app.isNil() ? 'no such app' : (app.terminate ? 'asked' : 'refused')")
    said = subprocess.run(["osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True, check=False)
    return None if said.stdout.strip() == "asked" else (said.stdout + said.stderr).strip()


def page_process(launched: Launched) -> int | None:
    """The renderer that runs the top page, which is the one that reads its cookies."""
    return next((event["process_id"] for event in launched.api.events("script_cookie")), None)


def by_quit(_fx: Fixture, _launched: Launched, browser: int) -> str | None:
    refused = quit_browser(browser)
    return f"the quit request failed: {refused}" if refused else None


def by_ctrl_c(_fx: Fixture, launched: Launched, _browser: int) -> str | None:
    """What a terminal does on Ctrl-C: SIGINT for the launcher and all it started, Brave included."""
    os.killpg(launched.launcher, signal.SIGINT)
    return None


def by_sigterm(_fx: Fixture, _launched: Launched, browser: int) -> str | None:
    os.kill(browser, signal.SIGTERM)
    return None


def by_limit(_fx: Fixture, _launched: Launched, _browser: int) -> str | None:
    return None


def end_after_page(launched: Launched) -> str | None:
    """End the session, but only after the process of its page is gone."""
    if not wait_until(lambda: not alive(launched.page), PAGE_GONE_SECONDS):
        return f"the page process {launched.page} still ran {PAGE_GONE_SECONDS} seconds later"
    time.sleep(1)
    launched.end()
    return None


def by_closed_tab(fx: Fixture, launched: Launched, _browser: int) -> str | None:
    # The last tab would take its window and the browser with it.
    launched.api.open_url(fx.origin + OTHER)
    tabs = launched.api.get("/api/browser/tabs")["tabs"]
    index = next((tab["index"] for tab in tabs if TITLE in tab["title"]), None)
    if index is None:
        return f"no tab is titled {TITLE}: {[tab['title'] for tab in tabs]}"
    launched.api.post("/api/browser/actions", {"action": "close_tab", "index": index})
    return end_after_page(launched)


def by_left_page(fx: Fixture, launched: Launched, _browser: int) -> str | None:
    return "the page did not leave" if fx.wait_beacons(["ends:other"], 30) else end_after_page(launched)


def by_killed_page(_fx: Fixture, launched: Launched, _browser: int) -> str | None:
    os.kill(launched.page, signal.SIGKILL)
    launched.killed = launched.page
    time.sleep(3)
    launched.end()
    return None


@dataclass(frozen=True)
class Case:
    stop: Callable[[Fixture, Launched, int], str | None]
    # What the browser's stream may end with.
    reasons: set[str]
    # The page process may be gone before the session ends.
    page_first: bool = False
    flags: tuple[str, ...] = ()
    query: str = ""


CASES = {
    "Brave quit": Case(by_quit, {"browser_shutdown"}, page_first=True),
    "Ctrl-C in the launcher's terminal": Case(by_ctrl_c, {"browser_shutdown"}, page_first=True),
    "Brave stopped by SIGTERM": Case(by_sigterm, {"browser_shutdown"}),
    "time limit with Brave left running": Case(by_limit, {"session_expired"},
                                               flags=("--duration-seconds", str(LIMIT_SECONDS))),
    "closed tab": Case(by_closed_tab, {"browser_shutdown", "clean_stop"}, page_first=True),
    "page left for another site": Case(by_left_page, {"browser_shutdown", "clean_stop"}, page_first=True, query=LEAVES),
    "page process killed": Case(by_killed_page, {"browser_shutdown", "clean_stop"}, page_first=True),
}


def cookie_reads(event: dict) -> int:
    """How many reads of `document.cookie` a record counts (protocol/native-network-v3.md, Script cookie access)."""
    payload = bytes.fromhex(event["payload"]) if event.get("type") == "script_cookie" else bytes(12)
    return int.from_bytes(payload[8:12], "little") if payload[4] == 2 and payload[5] & 16 else 0


def held_gap(event: dict) -> str | None:
    """Which of the counts a page process held is lost, for a gap that says so."""
    try:
        reason = bytes.fromhex(event["payload"]).decode() if event.get("type") == "gap" else ""
    except ValueError:
        return None
    return reason if reason in HELD_GAPS else None


def count_problems(killed: bool, reads: int, gaps: list[str]) -> list[str]:
    """All reads are counted, unless their page process was killed: then one gap says that some are not."""
    if killed:
        return [] if reads < COOKIE_READS and gaps == [READS_UNWRITTEN] else [
            f"{reads} of the killed page's {COOKIE_READS} cookie reads are counted and its gaps are {gaps}"]
    return ([] if reads == COOKIE_READS else [f"{reads} of the page's {COOKIE_READS} cookie reads are counted"]) + [
        f"the store names {reason}" for reason in gaps]


def ledger_problems(name: str, end: StreamEnd) -> list[str]:
    """What a healthy short session leaves in one stream's record: nothing dropped, burned or unpublished."""
    counts = {"queue drops": end.queue_drops, "burned": end.burned, "refused": end.refused}
    if end.reason != "process_exit":
        counts["unpublished"] = end.unpublished
    lost = ", ".join(f"{count} {what}" for what, count in counts.items() if count)
    return [f"the {name}'s end record counts {lost}"] if lost else []


def check(context: Context, name_of_case: str, launched: Launched, browser: int) -> None:
    case, ended = CASES[name_of_case], Ended(launched.directory)
    streams: Counter[int] = Counter()
    ends: dict[int, list[StreamEnd]] = {}
    reads, held = 0, []
    for event in ended.events():
        streams[event.get("process_id", 0)] += 1
        reads += cookie_reads(event)
        held += filter(None, [held_gap(event)])
        if event.get("type") == "capture_stream_end":
            end = decode_stream_end(event)
            ends.setdefault(end.process, []).append(end)
    killed = launched.killed
    problems = []
    if browser not in ends:
        problems.append("the browser stream has no end record")
    for process in streams:
        name = "browser" if process == browser else f"page process {process}"
        found = ends.get(process, [])
        final = [end for end in found if end.reason != "reconfigured"]
        if process != browser and len(final) != 1:
            problems.append(f"{name} has {len(final)} final end records over {streams[process]} records")
        for end in final:
            want = {"process_exit"} if process == killed else case.reasons
            if process != browser and (process != launched.page or case.page_first):
                want = want | {"process_exit"}
            if end.reason not in want:
                problems.append(f"{name} ended with {end.reason}, expected {' or '.join(sorted(want))}")
            problems += ledger_problems(name, end)
    problems += count_problems(killed is not None, reads, held)
    if killed is not None and killed not in ends:
        problems.append(f"the killed page process {killed} left no end record")
    if case.stop is not by_limit:
        flush = FLUSH.search(ended.browser_log())
        if flush is None:
            problems.append("the browser's log does not say that it delivered its queue to the broker")
        elif flush.group(1, 2) != ("0", "0"):
            problems.append(f"the browser's last delivery left records out: {flush.group(0)}")
    elif ended.broker_stop().get("reason") != "session_expired":
        problems.append(f"the broker stopped for {ended.broker_stop().get('reason')}")
    with ended.reading(context.backend) as api:
        completeness = api.get("/api/session/completeness")
    causes = [cause.get("code") for cause in completeness.get("causes") or []]
    problems += [f"the verdict names {code}" for code in UNPROVEN_END if code in causes]
    # The one loss a killed page leaves is the count it held.
    losses = [cause.get("code") for cause in completeness.get("causes") or [] if cause.get("certainty") == "loss"]
    want = ("incomplete",) if killed is not None else ("complete", "complete_with_named_exclusions")
    if completeness.get("verdict") not in want or losses != (["named_gap"] if killed is not None else []):
        problems.append(f"the verdict is {completeness.get('verdict')}: {causes}")
    named = ", ".join(sorted({end.reason for found in ends.values() for end in found}))
    context.report.check(ISSUE, name_of_case, problems,
                         f"{len(ends)} streams ended ({named}), nothing dropped, {reads} of {COOKIE_READS} cookie reads "
                         f"counted, verdict {completeness.get('verdict')}")


def run(context: Context) -> None:
    for name, case in CASES.items():
        with fixture().start() as fx:
            folder = re.sub(r"[^a-z0-9]+", "-", name.lower())
            try:
                launched = context.start(folder, fx, "/ends/index.html" + case.query, [*FLAGS, *case.flags])
            except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
                context.report.failed(ISSUE, name, f"the session did not start: {error}")
                continue
            try:
                missing = fx.wait_beacons(["ends:page", "ends:frame"], 60)
                browser = launched.browser()
                if missing or browser is None:
                    context.report.failed(ISSUE, name, f"no answer from {sorted(missing)}, browser process {browser}")
                    continue
                # Let the store take the page's records, so an early end is not what is measured.
                wait_until(lambda: len(launched.api.rows()) >= 10, 20)
                launched.page = page_process(launched)
                if launched.page is None or launched.launcher is None:
                    context.report.failed(ISSUE, name, f"page process {launched.page}, launcher {launched.launcher}")
                    continue
                refused = case.stop(fx, launched, browser)
                ended = not refused and (launched.wait_limit(LIMIT_SECONDS + 30) if case.stop is by_limit
                                         else launched.wait_ended(60))
                if not ended:
                    context.report.failed(ISSUE, name, refused or "the session did not end in time")
                    continue
                check(context, name, launched, browser)
            except (ApiError, OSError) as error:
                # Closing a tab needs the Accessibility permission of the app that runs reb-api.
                unavailable = case.stop is by_closed_tab and getattr(error, "code", "") == "dependency_unavailable"
                (context.report.skipped if unavailable else context.report.failed)(
                    ISSUE, name, f"{type(error).__name__}: {error}")
            finally:
                launched.close()
