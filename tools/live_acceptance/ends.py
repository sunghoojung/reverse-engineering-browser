"""How a session ends: every stream says so, whoever ended it.

Four sessions of one page and a frame of another site, each ended another way:
Brave quit by its user, Brave stopped by SIGTERM, the session's own time limit
with Brave left running, and a page process killed with SIGKILL before the
session ends. Each stream must leave its `capture_stream_end` record with the
reason that fits, and the numbers in it must add up. The page reads its cookies
nine times: the count of the ninth read stays in the page process until the
capture ends, so a session that asked for it in time has all nine.
"""

from __future__ import annotations

from collections import Counter
import json
import os
import re
import signal
import subprocess
import time

from live_acceptance.evidence import ApiError, StartError, wait_until
from live_acceptance.fixture import Fixture, bytes_response, text_response
from live_acceptance.pages import document
from live_acceptance.stored import Context, Ended, Launched, StreamEnd, decode_stream_end

ISSUE = "#629"
NAME = "ends"
FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture"]
# The shortest limit a session start accepts.
LIMIT_SECONDS = 60
FLUSH = re.compile(r"^REB_TRANSPORT_FLUSH .*?spill_dropped=(\d+) after_close=(\d+)", re.MULTILINE)
UNPROVEN_END = ("browser_end_missing", "burned_numbers_unverified")

COOKIE_READS = 9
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


def fixture() -> Fixture:
    fx = Fixture()
    fx.route("/ends/index.html", lambda _r: bytes_response(document(
        "session ends", READS + WORK % ("page", "page") + f"\n<iframe src={json.dumps(fx.cross_site_origin + '/ends/frame.html')}>"
        "</iframe>").encode(), "text/html; charset=utf-8"))
    fx.page("/ends/frame.html", document("session ends frame", WORK % ("frame", "frame")))
    fx.route("/ends/data", lambda _r: text_response("data", "text/plain"))
    return fx


def quit_browser(pid: int) -> str | None:
    """Ask one browser process to quit, as its Quit menu item does. Returns why it could not."""
    script = ("ObjC.import('AppKit'); const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier("
              f"{pid}); app.isNil() ? 'no such app' : (app.terminate ? 'asked' : 'refused')")
    said = subprocess.run(["osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True, check=False)
    return None if said.stdout.strip() == "asked" else (said.stdout + said.stderr).strip()


def page_process(launched: Launched, browser: int) -> int | None:
    """The renderer that runs the top page: the process whose stream compiled its `new Function`."""
    for event in launched.api.events("script_compiled"):
        if event["process_id"] != browser and event.get("tab_id") not in (None, "0"):
            return event["process_id"]
    return None


def by_quit(launched: Launched, browser: int) -> str | None:
    refused = quit_browser(browser)
    return f"the quit request failed: {refused}" if refused else None


def by_sigterm(_launched: Launched, browser: int) -> str | None:
    os.kill(browser, signal.SIGTERM)
    return None


def by_limit(_launched: Launched, _browser: int) -> str | None:
    return None


def by_killed_page(launched: Launched, browser: int) -> str | None:
    page = page_process(launched, browser)
    if page is None:
        return "no page process was found in the session's records"
    os.kill(page, signal.SIGKILL)
    launched.killed = page
    time.sleep(3)
    launched.end()
    return None


CASES = {
    "Brave quit": ([], by_quit, {"browser_shutdown"}),
    "Brave stopped by SIGTERM": ([], by_sigterm, {"browser_shutdown"}),
    "time limit with Brave left running": (["--duration-seconds", str(LIMIT_SECONDS)], by_limit, {"session_expired"}),
    "page process killed": ([], by_killed_page, {"browser_shutdown", "clean_stop"}),
}


def cookie_reads(event: dict) -> int:
    """How many reads of `document.cookie` a record counts (protocol/native-network-v3.md, Script cookie access)."""
    payload = bytes.fromhex(event["payload"]) if event.get("type") == "script_cookie" else bytes(12)
    return int.from_bytes(payload[8:12], "little") if payload[4] == 2 and payload[5] & 16 else 0


# Its user quits a browser by closing its tabs, and a killed page writes nothing
# more, so what the page process still held is lost, as the contract says
# (protocol/native-stream-end-v1.md, The last counts).
ENDS_PAGES_FIRST = ("Brave quit", "page process killed")


def ledger_problems(name: str, end: StreamEnd) -> list[str]:
    """What a healthy short session leaves in one stream's record: nothing dropped, burned or unpublished."""
    counts = {"queue drops": end.queue_drops, "burned": end.burned, "refused": end.refused}
    if end.reason != "process_exit":
        counts["unpublished"] = end.unpublished
    lost = ", ".join(f"{count} {what}" for what, count in counts.items() if count)
    return [f"the {name}'s end record counts {lost}"] if lost else []


def check(context: Context, case: str, launched: Launched, browser: int, reasons: set[str]) -> None:
    ended = Ended(launched.directory)
    streams: Counter[int] = Counter()
    ends: dict[int, list[StreamEnd]] = {}
    reads = 0
    for event in ended.events():
        streams[event.get("process_id", 0)] += 1
        reads += cookie_reads(event)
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
            want = {"process_exit"} if process == killed else reasons
            if process not in (browser, killed, launched.page) or case in ENDS_PAGES_FIRST:
                want = want | {"process_exit"}
            if end.reason not in want:
                problems.append(f"{name} ended with {end.reason}, expected {' or '.join(sorted(want))}")
            problems += ledger_problems(name, end)
    if case not in ENDS_PAGES_FIRST and reads != COOKIE_READS:
        problems.append(f"{reads} of the page's {COOKIE_READS} cookie reads are counted")
    if killed is not None and killed not in ends:
        problems.append(f"the killed page process {killed} left no end record")
    if case != "time limit with Brave left running":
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
    if completeness.get("verdict") not in ("complete", "complete_with_named_exclusions"):
        problems.append(f"the verdict is {completeness.get('verdict')}: {causes}")
    named = ", ".join(sorted({end.reason for found in ends.values() for end in found}))
    context.report.check(ISSUE, case, problems,
                         f"{len(ends)} streams ended ({named}), nothing dropped, verdict {completeness.get('verdict')}")


def run(context: Context) -> None:
    for case, (flags, stop, reasons) in CASES.items():
        with fixture().start() as fx:
            name = case.replace(" ", "-").lower()
            try:
                launched = context.start(name, fx, "/ends/index.html", [*FLAGS, *flags])
            except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
                context.report.failed(ISSUE, case, f"the session did not start: {error}")
                continue
            try:
                missing = fx.wait_beacons(["ends:page", "ends:frame"], 60)
                browser = launched.browser()
                if missing or browser is None:
                    context.report.failed(ISSUE, case, f"no answer from {sorted(missing)}, browser process {browser}")
                    continue
                # Let the store take the page's records, so an early end is not what is measured.
                wait_until(lambda: len(launched.api.rows()) >= 10, 20)
                launched.page = page_process(launched, browser)
                refused = stop(launched, browser)
                ended = not refused and (launched.wait_limit(LIMIT_SECONDS + 30) if stop is by_limit
                                         else launched.wait_ended(60))
                if not ended:
                    context.report.failed(ISSUE, case, refused or "the session did not end in time")
                    continue
                check(context, case, launched, browser, reasons)
            except (ApiError, OSError) as error:
                context.report.failed(ISSUE, case, f"{type(error).__name__}: {error}")
            finally:
                launched.close()
