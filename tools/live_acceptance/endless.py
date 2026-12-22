"""Records of a task that never ends arrive while it runs, and outlive its process.

An interpreter's main loop is one long task. Browsers through v0.6.0 sent a
thread's Wasm records when a task ended, so such a loop kept its last ones, and
a closed page lost them. The page here embeds a document of another site, which
has a process of its own and loops until the page removes it. The browser then
ends that process in the middle of the task. The store must show the loop's
records while it runs, and afterwards still hold every record with its document
and its tab.
"""

from __future__ import annotations

import hashlib
import json
import time

from live_acceptance.binary import _name, _section, wasm_dispatch
from live_acceptance.fixture import Fixture, bytes_response, cors
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "#626"
NAME = "endless"
MODULE = wasm_dispatch() + _section(0, _name("reb-endless") + b"loop")
MODULE_SHA256 = hashlib.sha256(MODULE).hexdigest()
CLOSE_AFTER_SECONDS = 6
FRESH_NS = 1_500_000_000

OPENER = document("endless opener", """<p>A document of another site loops below.</p>
<script>
REB.run('endless:removed', async () => {
  const frame = document.createElement('iframe');
  frame.src = new URL('/endless/loop.html', '__OTHER__');
  document.body.append(frame);
  await REB.wait('endless:close', 60);
  frame.remove();
  return true;
});
</script>""")

LOOP = document("endless loop", """<script>
WebAssembly.instantiateStreaming(fetch('/endless/loop.wasm')).then(async ({instance}) => {
  await REB.beacon('endless:looping', true);
  setTimeout(() => { for (let at = 0; ; at++) instance.exports.pick(at & 3); }, 0);
});
</script>""")


class State:
    def __init__(self) -> None:
        self.live = 0
        self.age_ns = 0
        self.after = 0


STATE = State()


def install(fx: Fixture, _options: Options) -> None:
    # The other site's origin is known once the server listens.
    fx.route("/endless/index.html", lambda _r: bytes_response(
        OPENER.replace("'__OTHER__'", json.dumps(fx.cross_site_origin)).encode(), "text/html; charset=utf-8"))
    fx.page("/endless/loop.html", LOOP)
    fx.route("/endless/loop.wasm", lambda r: bytes_response(MODULE, "application/wasm", cors(r)))


def loop_records(run: Run) -> list[dict]:
    modules = {artifact["artifact_id"] for artifact in run.api.artifacts() if artifact.get("sha256") == MODULE_SHA256}
    return [event for event in run.api.events("wasm_dispatch_observation") if event.get("artifact_id") in modules]


def drive(run: Run) -> None:
    global STATE
    STATE = State()
    run.open("/endless/index.html")
    if not run.wait(ISSUE, ["endless:looping"], 60):
        run.fixture.release("endless:close")
        ok, value = run.result("endless:removed")
        if not ok:
            run.report.failed(ISSUE, "endless page", str(value))
        return
    time.sleep(CLOSE_AFTER_SECONDS)
    running = loop_records(run)
    STATE.live = len(running)
    if running:
        # Two reads a second apart: the loop has not returned, and its records keep coming.
        newest = max(int(event["monotonic_time_ns"]) for event in running)
        time.sleep(1.5)
        STATE.age_ns = max(int(event["monotonic_time_ns"]) for event in loop_records(run)) - newest
    run.fixture.release("endless:close")
    run.wait(ISSUE, ["endless:removed"], 30)
    time.sleep(3)
    STATE.after = len(loop_records(run))


def verify(run: Run) -> None:
    report = run.report
    problems = []
    if not STATE.live:
        problems.append("no record of the loop was stored while it ran")
    elif STATE.age_ns < FRESH_NS // 2:
        problems.append(f"the newest record moved {STATE.age_ns / 1e9:.2f} s in 1.5 s of looping")
    report.check(ISSUE, "records arrive during an endless task", problems,
                 f"{STATE.live} records stored before the task ended, and more a second later")

    records = loop_records(run)
    problems = []
    if len(records) < STATE.live:
        problems.append(f"{len(records)} records after the process ended, {STATE.live} before")
    indexes = sorted((event.get("wasm_observation") or {}).get("sample_index", -1) for event in records)
    if indexes != list(range(len(indexes))):
        problems.append(f"the loop's ordinals end at {indexes[-1] if indexes else None} over {len(indexes)} records")
    frames = {event.get("frame_id") for event in records}
    tabs = {event.get("tab_id") for event in records}
    if len(frames) != 1 or frames & {"0", None}:
        problems.append(f"the records name documents {sorted(map(str, frames))}")
    if len(tabs) != 1 or tabs & {"0", None}:
        problems.append(f"the records name tabs {sorted(map(str, tabs))}")
    report.check(ISSUE, "ending the looping process keeps every record", problems,
                 f"{len(records)} records with one document and one tab, ordinals 0 to {len(records) - 1}")
