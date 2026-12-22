"""A complete recording of a page with a worker, a Wasm module, a request and a second tab, read back.

`tools/first-real-recording.py` judges one page at a time and replays it. This
session has two tabs at once and is ended by quitting Brave, as a person would
do it, and what is read afterwards is what a researcher asks a recording for: is
it whole, which functions ran, and where in the run did this request start.
"""

from __future__ import annotations

import re
import subprocess
import time

from live_acceptance.binary import wasm_dispatch
from live_acceptance.ends import quit_browser
from live_acceptance.evidence import ApiError, StartError
from live_acceptance.fixture import Fixture, bytes_response, text_response
from live_acceptance.pages import document
from live_acceptance.stored import Context, Ended

ISSUE = "Complete recording"
NAME = "recorded"
FLAGS = ["--localhost-only", "--fresh-profile", "--confirm-sensitive-capture", "--complete-recording"]
MAIN_THREAD, WORKER = 1, 2
TARGET = "/recorded/asked"
END_LINE = re.compile(r"Recording COMPLETE \([^\n]*?\); (\d+ of \d+ streams are whole)")
SETTLED = ("ended", "producer_gone")

INDEX = document("complete recording", f"""<p id=out>working</p>
<script>
function rebRecordedLoop(program) {{
  let sum = 0;
  for (const step of program) {{
    if (step & 1) sum += step; else sum ^= step;
  }}
  return sum;
}}
REB.run('recorded:' + location.search.slice(1), async () => {{
  const {{instance}} = await WebAssembly.instantiateStreaming(fetch('/recorded/dispatch.wasm'));
  let picks = 0;
  for (let at = 0; at < 200; at++) picks += instance.exports.pick(at & 3);
  const worker = new Worker('/recorded/worker.js');
  const doubled = await new Promise(resolve => {{ worker.onmessage = event => resolve(event.data); worker.postMessage(21); }});
  const asked = await (await fetch('{TARGET}' + location.search)).text();
  const sum = rebRecordedLoop(Array.from({{length: 500}}, (_, at) => at));
  document.getElementById('out').textContent = 'done';
  return {{picks, doubled, asked, sum}};
}});
</script>""")


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/recorded/index.html", INDEX)
    fx.script("/recorded/worker.js", "onmessage = event => postMessage(event.data * 2);")
    fx.route("/recorded/dispatch.wasm", lambda _r: bytes_response(wasm_dispatch(), "application/wasm"))
    fx.route(TARGET, lambda _r: text_response("answered", "text/plain"))
    return fx


def listing(api) -> dict:
    """The decoder's verdict, once it has read every stream."""
    deadline = time.monotonic() + 300
    while True:
        answer = api.get("/api/recording/streams")
        if (answer.get("recording") or {}).get("verdict") != "pending" or time.monotonic() >= deadline:
            return answer
        time.sleep(1)


def functions(api, stream: int) -> list[dict]:
    found, cursor = [], None
    while True:
        page = api.get("/api/recording/functions", stream=stream, limit=500, cursor=cursor)
        found += page["functions"]
        cursor = page.get("next_cursor")
        if not cursor:
            return found


def check_whole(context: Context, ended: Ended, log: str, api) -> list[dict]:
    answer = listing(api)
    recording, streams = answer.get("recording") or {}, answer.get("streams") or []
    kinds = [stream.get("thread_kind") for stream in streams]
    problems = []
    whole = f"{len(streams)} of {len(streams)} streams are whole"
    said = END_LINE.search(log)
    if said is None or said.group(1) != whole:
        problems.append(f"the end line is {said.group(0) if said else None}, not Recording COMPLETE with {whole}")
    if recording.get("verdict") != "complete" or not all((s.get("verdict") or {}).get("whole") for s in streams):
        problems.append(f"the decoder says {recording.get('verdict')}: {recording.get('reasons')}")
    if kinds.count(MAIN_THREAD) < 2 or kinds.count(WORKER) != 2:
        problems.append(f"streams of thread kinds {sorted(kinds)}, expected a main thread and a worker for each of two tabs")
    states = sorted({str(stream.get("state")) for stream in streams} - set(SETTLED))
    if states:
        problems.append(f"streams ended as {states}")
    completeness = api.get("/api/session/completeness")
    judged = completeness.get("recording") or {}
    if judged.get("state") != "judged" or judged.get("complete") is not True:
        problems.append(f"the session's verdict reads the recording as {judged.get('state')}, complete "
                        f"{judged.get('complete')}")
    rings = [check.get("reason") for check in api.summary().get("checks", [])
             if str(check.get("reason", "")).startswith("recording_")]
    if rings:
        problems.append(f"gaps {rings}")
    context.report.check(ISSUE, "two tabs recorded whole", problems,
                         f"{whole}; {kinds.count(MAIN_THREAD)} main threads and {kinds.count(WORKER)} workers")
    return streams


def check_read_back(context: Context, ended: Ended, streams: list[dict], api) -> None:
    pages = [stream for stream in streams if stream.get("thread_kind") == MAIN_THREAD
             and (stream["verdict"].get("outside_inputs") or {}).get("crossings")]
    problems = []
    for stream in streams:
        verdict = stream["verdict"]
        coverage = verdict.get("coverage") or {}
        if not (coverage.get("javascript") and coverage.get("wasm") and coverage.get("outside_inputs")):
            problems.append(f"stream {stream['stream']} covers {coverage}")
        if verdict.get("unknown_records"):
            problems.append(f"stream {stream['stream']} has {verdict['unknown_records']} records of an unknown kind")
    crossings = sum(stream["verdict"]["outside_inputs"]["crossings"] for stream in pages)
    if len(pages) < 2:
        problems.append(f"{len(pages)} main threads crossed into the browser, expected both tabs")
    context.report.check(ISSUE, "outside inputs", problems,
                         f"{crossings} calls between the pages and the browser, and no record of an unknown kind")

    problems, described = [], []
    for stream in pages:
        kinds = {"js": 0, "wasm": 0}
        for entry in functions(api, stream["stream"]):
            if entry.get("steps"):
                kinds[entry["function"]["kind"]] += 1
        described.append(f"stream {stream['stream']}: {kinds['js']} JavaScript and {kinds['wasm']} Wasm functions")
        if not all(kinds.values()):
            problems.append(described[-1] + " with branches")
    context.report.check(ISSUE, "functions that ran", problems, "; ".join(described))

    problems, places = [], []
    requests = [event for event in ended.events() if event.get("type") in ("request_target", "request_initiated")]
    # The browser names a request's address, and which page process and number asked for it.
    asked = {(event["initiator_process_id"], str(event["initiator_request_id"])) for event in requests
             if event["type"] == "request_target" and TARGET.encode() in bytes.fromhex(event.get("payload") or "")}
    by_process = {stream["process_id"]: stream["stream"] for stream in pages}
    sent = [event for event in requests if event["type"] == "request_initiated"
            and (event["process_id"], str(event["request_id"])) in asked and event["process_id"] in by_process]
    if len(sent) != len(pages):
        problems.append(f"{len(sent)} of the pages' {len(pages)} requests of {TARGET} name the page's own record")
    for event in sent:
        found = api.get("/api/recording/locate", stream=by_process[event["process_id"]],
                        process_id=event["process_id"], sequence=event["sequence_number"])
        step = (found.get("located") or {}).get("step")
        places.append(f"step {step} of stream {by_process[event['process_id']]}")
        if step is None:
            problems.append(f"event {event['sequence_number']} was not located: {str(found)[:300]}")
    context.report.check(ISSUE, "where a request was made", problems, "; ".join(places))


def run(context: Context) -> None:
    with fixture().start() as fx:
        try:
            launched = context.start("session", fx, "/recorded/index.html?one", FLAGS, 700)
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            context.report.failed(ISSUE, "session start", str(error))
            return
        try:
            missing = fx.wait_beacons(["recorded:one"], 180)
            launched.api.open_url(fx.origin + "/recorded/index.html?two")
            missing |= fx.wait_beacons(["recorded:two"], 180)
            answers = [fx.beacon("recorded:one"), fx.beacon("recorded:two")]
            if missing or answers[0] != answers[1] or not (answers[0] or {}).get("ok"):
                context.report.failed(ISSUE, "recorded pages", f"the tabs answered {answers}")
                return
            time.sleep(3)
            browser = launched.browser()
            refused = quit_browser(browser) if browser else "its process was not found"
            if refused or not launched.wait_ended(300):
                context.report.failed(ISSUE, "Brave quit", refused or "the session did not end within 300 seconds")
                return
            ended = Ended(launched.directory)
            with ended.reading(context.backend) as api:
                streams = check_whole(context, ended, launched.session.log_text, api)
                check_read_back(context, ended, streams, api)
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, "complete recording", f"{type(error).__name__}: {error}")
        finally:
            launched.close()
