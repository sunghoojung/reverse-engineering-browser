"""Which browser properties a page reads as it loads, and what it was given.

A page reads them in its first script, so a hook put in after the load comes too late and would see none. This arms
one document-start script for the page's own top document, reloads the page once, and reads what the script reports.
What the capture itself recorded of such reads is laid beside it: a read that the watch missed is then named and
never looks like none."""

from __future__ import annotations

from collections import Counter
import json
import time

from .mcp import Refused
from .session import Session

READY = 15          # seconds for the browser to take the script, and for the page to come back
PAUSE = 0.1

# Runs in the page before its own scripts. It takes what it needs first, as the page may replace it.
HOOK = """(() => { const {stringify} = JSON, text = String, tell = (...row) => report(stringify(row));
 const canvas = CanvasRenderingContext2D.prototype, measure = canvas.measureText;
 canvas.measureText = function (written) {
   const result = measure.apply(this, arguments);
   tell('CanvasRenderingContext2D.measureText', text(written), this.font, result.width); return result; };
 for (const key of Object.getOwnPropertyNames(Navigator.prototype)) {
   const own = Object.getOwnPropertyDescriptor(Navigator.prototype, key);
   if (!own.get || !own.configurable) continue;
   Object.defineProperty(Navigator.prototype, key, {...own, get() {
     const value = own.get.call(this); tell('Navigator.' + key, text(value)); return value; }}); } })()"""
WATCHED = "every property of navigator and canvas measureText"


class NotWatched(Exception):
    """The page could not be reloaded under the watch, so nothing is known of its reads."""


class _Watch:
    """The page's Console with one armed document-start script."""

    def __init__(self, session: Session, binding: str, target: str, origin: str):
        self.session, self.target, self.after, self.dropped, self.rows = session, target, "0", 0, []
        self.console = self._act(action="connect_live", binding_id=binding, target_id=target, confirm_live=True)["session_id"]
        try:
            armed = self._act(action="arm_document_start", session_id=self.console, confirm_document_start=True,
                              scripts=[{"origin": origin, "frame": "top", "source": HOOK}])["document_start"]
            if armed["status"] != "ok" or not armed["scripts"]:
                raise NotWatched(armed.get("text") or armed.get("message") or "the browser did not take the script")
            self.script = armed["scripts"][0]["script_id"]
        except (Refused, NotWatched):
            self.stop()
            raise

    def _act(self, **body) -> dict:
        return self.session.client.call("native_console_action", body=body)

    def read(self) -> dict:
        """Takes in what was reported since the last read, and gives the state. This asks the browser for no document, so it
        is safe while one goes and another comes."""
        while True:
            state = self.session.client.call("get_native_console_document_start", after_sequence=self.after)["document_start"]
            if state["status"] != "ok":
                raise NotWatched(state.get("message") or f"the browser answers {state['status']}")
            output = state["output"]
            self.dropped = output["dropped"]
            for row in output["records"]:
                self.after = row["sequence"]
                self.rows += [row] if row["script_id"] == self.script else []
            if not output["more"]:
                return state

    def until(self, ready, why: str) -> None:
        deadline = time.monotonic() + READY
        while not ready(self.read()):
            if time.monotonic() > deadline:
                raise NotWatched(why)
            time.sleep(PAUSE)

    def reload(self) -> None:
        self._act(action="evaluate", session_id=self.console, target_id=self.target, source="setTimeout(() => location.reload(), 0)")

    def stop(self) -> None:
        """Takes the script away and closes the Console, whichever of the two fails."""
        try:
            self._act(action="clear_document_start", session_id=self.console)
        finally:
            self._act(action="stop", session_id=self.console)


def watch(session: Session, binding: str, target: str, origin: str, seconds: float) -> list[dict]:
    """Reloads the page under the watch and gives the records of the document it became, for that many seconds."""
    here = _Watch(session, binding, target, origin)
    try:
        here.until(lambda state: not state["pending_renderer_processes"], "the browser did not take the script in time")
        here.reload()
        here.until(lambda state: here.rows, f"no new document of {origin} began within {READY} seconds of the reload. "
                   "get_browser_snapshot says whether a dialog holds the page")
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            time.sleep(min(PAUSE, max(end - time.monotonic(), 0)))
            here.read()
        here.read()
    finally:
        here.stop()
    if here.dropped:
        session.miss(f"{here.dropped} reads", "the browser gave them up before they were read; lower --seconds")
    wrong = [row["text"] for row in here.rows if row["record"] in ("script_error", "refused")]
    if wrong:
        session.miss("part of the reads", f"the watch failed in the page: {wrong[0][:200]}")
    documents = {row["document_id"] for row in here.rows if row["record"] == "injected"}
    if len(documents) > 1:
        session.miss("one load alone", f"the page opened {len(documents)} documents of its own, and these are the reads of them all")
    return [row for row in here.rows if row["record"] == "report"]


def captured(session: Session) -> Counter | None:
    """The property reads that the capture recorded in the whole session, by name. Most are kept once for each process."""
    out: Counter = Counter()
    missing = len(session.missing)
    for event in session.pages("the property reads of the capture", "get_events", "events", type="property_read"):
        payload = event["payload"]
        out[bytes.fromhex(payload).decode("utf-8", "replace") if isinstance(payload, str) else "?"] += 1
    return out if len(session.missing) == missing else None


def report(session: Session, binding: str, target: str, origin: str, seconds: float) -> None:
    rows = Counter(row["text"] for row in watch(session, binding, target, origin, seconds))
    print(f"{sum(rows.values())} reads, {len(rows)} different, first use first, from before the page's first script")
    print(f"watched: {WATCHED}, in the top document. Its frames and workers are not watched")
    for text, count in rows.items():
        name, *values = json.loads(text)
        line = f"  x{count} {name} = {json.dumps(values if len(values) > 1 else values[0], ensure_ascii=False)}"
        print(line if len(line) <= 300 else line[:297] + "...")
    seen, recorded = {json.loads(text)[0] for text in rows}, captured(session)
    if recorded is None:
        return
    unseen = sorted(name for name in recorded if name.partition(".")[0] in ("Navigator", "WorkerNavigator") and name not in seen)
    if unseen:
        session.miss(f"the values of {', '.join(unseen)}", "the capture holds a read of each, and this load showed none: an earlier page, "
                     "a frame or a worker read it, or it is read later than --seconds")
    others = sorted(set(recorded) - set(unseen) - seen)
    if others:
        print("the capture holds reads of these too, without their values: " + ", ".join(others))
