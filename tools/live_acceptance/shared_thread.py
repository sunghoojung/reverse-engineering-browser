"""A document that goes while it is stopped, and whose process lives on for another one.

Documents of one site that opened each other share one thread, so the stop of
one holds them all. When the stopped one goes, the others must run again at
once. The first build of 2026-12-23 kept the stop of a closed tab until its
lease ran out, a minute later, with no document left to resume. A tab that
nothing shares its process with does not show that, since its process ends with
it. Each case first looks, which gives plain data, and then judges that data, as
in `pausing_cases`.
"""

from __future__ import annotations

from dataclasses import dataclass
import time

from live_acceptance.evidence import Api, ApiError, wait_until
from live_acceptance.fixture import Fixture, html_response
from live_acceptance.pages import document
from live_acceptance.pausing_cases import attempt, unlike
from live_acceptance.pausing_page import Debugger, document_at
from live_acceptance.report import Report

# A page that does not answer is given half a second by Chromium before its tab closes.
SOON_SECONDS = 5
LOOK_SECONDS = 10
# A hidden tab's timer runs once a second, so it tells of itself every five.
STILL_SECONDS = 6
# What a page sent before it stopped has arrived.
SETTLE_SECONDS = 0.3
# The accessibility tree of a new page comes late, and a press before that opens nothing.
PRESSES = 4
TAB, WINDOW = "Open a tab", "Open a window"

OPENER = document("pausing opener", f"""<button onclick="show()">{TAB}</button><button onclick="show('width=400,height=300')">{WINDOW}</button>
<script>const show = shape => window.open('/pausing/case.html' + location.search + '-opened', '_blank', shape);</script>
<script src="/pausing/cases.js"></script>""")


def other_site_page(other: str) -> str:
    """Two frames of another site in one process, and a window of that site in the same one."""
    return document("pausing other site", f"""<iframe id="kept"></iframe><iframe id="removed"></iframe>
<button onclick="show()">{WINDOW}</button>
<script>
let opened;
const there = part => '{other}/pausing/case.html' + location.search + part;
const show = () => {{ opened = window.open(there('-opened'), '_blank', 'width=400,height=300'); }};
for (const frame of document.querySelectorAll('iframe')) frame.src = there('-' + frame.id);
REB.wait('pausing:let-go:' + location.search.slice(1), 200)
  .then(() => opened ? opened.close() : document.getElementById('removed').remove());
</script>""")


@dataclass(frozen=True)
class Way:
    """`goes` and `stays` are what the queries of the two documents end with."""

    name: str
    page: str
    goes: str
    stays: str
    press: str = ""
    # By the browser's own action; else a page of another process does it.
    closes: bool = False
    frame: str = "top"


WAYS = (
    Way("a frame removed by a parent in another process", "other-site.html", "-removed", "-kept", frame="child"),
    Way("a tab closed behind the one it opened", "opener.html", "", "-opened", TAB, closes=True),
    Way("a tab closed in front of its opener", "opener.html", "-opened", "", TAB, closes=True),
    Way("a popup window closed", "opener.html", "-opened", "", WINDOW, closes=True),
    Way("a popup window closed by an opener in another process", "other-site.html", "-opened", "-kept", WINDOW),
)


def install(fx: Fixture) -> None:
    fx.page("/pausing/opener.html", OPENER)
    # The other origin has its port only once the fixture runs.
    fx.route("/pausing/other-site.html", lambda _r: html_response(other_site_page(fx.cross_site_origin)))


class Refused(Exception):
    """The app that runs reb-api has no Accessibility permission, or this is no Mac."""


def browser_action(api: Api, body: dict) -> None:
    try:
        api.post("/api/browser/actions", body)
    except ApiError as error:
        if error.code == "dependency_unavailable" or error.status == 501:
            raise Refused(str(error)) from error
        raise


def beats(fx: Fixture, query: str) -> int:
    return len(fx.beacons(f"pausing:beat:{query}"))


def ends(api: Api) -> list[str]:
    """Why each authorization of the session ended, as the evidence has it."""
    details = [(event.get("debugger_observation") or {}).get("detail") or {} for event in api.events("debugger_attached")]
    return [str(detail.get("clear")) for detail in details if detail.get("phase") == "detach"]


def opened(api: Api, fx: Fixture, way: Way, base: str) -> None:
    api.open_url(f"{fx.origin}/pausing/{way.page}?{base}")
    wanted = [f"pausing:open:{base}{part}" for part in (way.goes, way.stays)]
    if way.press:
        first = f"pausing:open:{base}" + ("-kept" if way.page == "other-site.html" else "")
        fx.wait_beacons([first], 60)
        for _ in range(PRESSES):
            browser_action(api, {"action": "click", "role": "button", "name": way.press})
            if not fx.wait_beacons([f"pausing:open:{base}-opened"], 3):
                break
    missing = fx.wait_beacons(wanted, 10 if way.press else 60)
    if missing:
        raise ApiError(200, "no_page", f"no answer from {sorted(missing)}")


def leave(api: Api, fx: Fixture, way: Way, base: str) -> None:
    if not way.closes:
        fx.release(f"pausing:let-go:{base}")
        return
    title = f"pausing {base}{way.goes}"
    tabs = api.get("/api/browser/tabs")["tabs"]
    index = next((tab["index"] for tab in tabs if tab["title"] == title), None)
    if index is None:
        raise ApiError(200, "no_tab", f"no tab is titled {title}: {[tab['title'] for tab in tabs]}")
    browser_action(api, {"action": "close_tab", "index": index})


def look(api: Api, fx: Fixture, way: Way, number: int) -> dict:
    base = f"idle&shared-{number}"
    try:
        opened(api, fx, way, base)
        target = document_at(api, f"?{base}{way.goes}", way.frame)
        if target is None:
            raise ApiError(200, "no_document", f"the Console does not list {base}{way.goes}")
        debugger, earlier = Debugger(api, target), len(ends(api))
        debugger.act("select_document", confirm_pause=True)
        debugger.act("pause", confirm_pause=True)
        if debugger.paused() is None:
            raise ApiError(200, "no_pause", f"{base}{way.goes} did not stop when asked to")
        time.sleep(SETTLE_SECONDS)
        before = beats(fx, base + way.stays)
        time.sleep(STILL_SECONDS)
        seen = {"still": beats(fx, base + way.stays) == before}
        started = time.monotonic()
        leave(api, fx, way, base)
    except Refused as error:
        return {"refused": str(error)}

    def ended() -> dict | None:
        state = debugger.state()
        return state if state.get("availability") == "available" and state.get("document") is None else None

    state = wait_until(ended, LOOK_SECONDS, 0.2)
    seen["seconds"] = round(time.monotonic() - started, 1) if state else None
    state = state or debugger.state()
    seen |= {"paused": state.get("paused"), "last_clear": state.get("last_clear")}
    seen["runs"] = bool(wait_until(lambda: beats(fx, base + way.stays) > before + 1, LOOK_SECONDS, 0.2))
    wait_until(lambda: len(ends(api)) > earlier, LOOK_SECONDS, 0.5)
    return {**seen, "recorded": ends(api)[earlier:]}


def judge(seen: dict) -> list[str]:
    # Otherwise the two did not share a thread, and the case proves nothing.
    problems = unlike("the other document stood still while this one was stopped", seen["still"], True)
    if seen["seconds"] is None or seen["seconds"] > SOON_SECONDS:
        problems.append("the document still held the debugger" if seen["seconds"] is None
                        else f"the debugger let the document go after {seen['seconds']} s")
    return (problems + unlike("paused", seen["paused"], False) + unlike("last_clear", seen["last_clear"], "navigated")
            + unlike("the other document goes on", seen["runs"], True)
            + unlike("the end in the evidence", seen["recorded"], ["navigated"]))


def check(report: Report, issue: str, api: Api, fx: Fixture) -> None:
    for number, way in enumerate(WAYS, 1):
        attempt(report, issue, f"{way.name} while paused", lambda way=way, number=number: look(api, fx, way, number),
                judge, "the other document of its process ran again at once, and nothing is held")
