"""JavaScript dispatch in every kind of worker and worklet (#674, #681).

The session arms the interpreter of each realm's own script before the page
loads. Each realm runs its loop, and its records must carry that realm, an owner
that fits it and a context of its own. Two workers of one script must count from
0 apart, a worker ended in its endless loop must leave the others recording, and
a service worker that compiles nothing after it was armed must not be silent.
"""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import subprocess
import time

from live_acceptance.evidence import ApiError, StartError, summary_checks
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document
from live_acceptance.stored import Context, Launched

ISSUE = "#674"
NAME = "workers"
FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture"]
REALMS = {1: "document", 2: "dedicated worker", 3: "shared worker", 4: "service worker", 5: "worklet",
          6: "audio worklet"}
STEPS = 5


def interpreter(name: str, after: str) -> str:
    """One realm's script: an interpreter that dispatches STEPS times for each program it is given."""
    return f"""/* reb worker realm: {name} */
function interpret(bytecode) {{
  let instructionPointer = 0, state = 0;
  while (true) {{
    switch (bytecode[instructionPointer++]) {{
      case 1: state += bytecode[instructionPointer++]; break;
      case 2: state ^= 85; break;
      case 3: state = state * 31 | 0; break;
      default: return state;
    }}
  }}
}}
const PROGRAM = [1, 7, 2, 3, 2, 0];
{after}
"""


POST = "postMessage(interpret(PROGRAM));"
# A task that never ends. It waits between programs, so its records do not fill the ring the realms share.
LOOPING = """postMessage(interpret(PROGRAM));
while (true) { interpret(PROGRAM); const until = performance.now() + 20; while (performance.now() < until); }"""
SCRIPTS = {
    "page": interpreter("page", "globalThis.pageAnswer = interpret(PROGRAM);"),
    "url": interpreter("url", POST),
    "blob": interpreter("blob", POST),
    "data": interpreter("data", POST),
    "module": interpreter("module", POST + " export {};"),
    "nested": interpreter("nested", POST),
    "imported": interpreter("imported", "globalThis.importedAnswer = interpret(PROGRAM);"),
    "pair": interpreter("pair", POST),
    "ended": interpreter("ended", LOOPING),
    "shared": interpreter("shared", "onconnect = event => event.ports[0].postMessage(interpret(PROGRAM));"),
    "service": interpreter("service", """
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', event => event.waitUntil(clients.claim()));
self.addEventListener('message', event => event.source.postMessage(interpret(PROGRAM)));"""),
    "paint": interpreter("paint", """
registerPaint('reb-paint', class { paint(context, size) { interpret(PROGRAM); context.fillRect(0, 0, 9, 9); } });"""),
    "audio": interpreter("audio", """
registerProcessor('reb-audio', class extends AudioWorkletProcessor {
  constructor() { super(); this.port.postMessage(interpret(PROGRAM)); }
  process() { return false; }
});"""),
}


@dataclass(frozen=True)
class Expected:
    realm: int
    # Whether the record names the context that created this one.
    owned: bool
    contexts: int = 1


EXPECTED = {
    "page": Expected(1, False), "url": Expected(2, True), "blob": Expected(2, True), "data": Expected(2, True),
    "module": Expected(2, True), "nested": Expected(2, True), "imported": Expected(2, True),
    "pair": Expected(2, True, 2), "ended": Expected(2, True), "shared": Expected(3, False),
    "service": Expected(4, False), "paint": Expected(5, True), "audio": Expected(6, True),
}
SLOTS = list(SCRIPTS)
NESTING = "const inner = new Worker('/workers/nested.js'); inner.onmessage = event => postMessage(event.data);"
IMPORTING = "importScripts('/workers/imported.js'); postMessage(globalThis.importedAnswer);"

INDEX = document("worker dispatch", f"""<script src="/workers/page.js"></script>
<div id=painted style="width:40px;height:40px;background-image:paint(reb-paint)"></div>
<script>
const answer = (target, start) => new Promise((resolve, reject) => {{
  target.onmessage = event => resolve(event.data);
  target.onerror = event => reject(new Error(String(event.message || event.type)));
  if (start) start(target);
}});
const worker = (url, options) => answer(new Worker(url, options));
REB.run('workers:ran', async () => {{
  const ended = new Worker('/workers/ended.js');
  const got = {{page: globalThis.pageAnswer, ended: await answer(ended)}};
  got.url = await worker('/workers/url.js');
  got.blob = await worker(URL.createObjectURL(new Blob([{json.dumps(SCRIPTS["blob"])}], {{type: 'text/javascript'}})));
  got.data = await worker('data:text/javascript,' + encodeURIComponent({json.dumps(SCRIPTS["data"])}));
  got.module = await worker('/workers/module.js', {{type: 'module'}});
  got.nested = await worker('/workers/nesting.js');
  got.imported = await worker('/workers/importing.js');
  ended.terminate();
  got.pair = (await Promise.all([worker('/workers/pair.js'), worker('/workers/pair.js')]))[0];
  const shared = new SharedWorker('/workers/shared.js');
  got.shared = await answer(shared.port);
  await navigator.serviceWorker.register('/workers/service.js', {{scope: '/workers/'}});
  const registration = await navigator.serviceWorker.ready;
  got.service = await new Promise(resolve => {{
    navigator.serviceWorker.onmessage = event => resolve(event.data);
    navigator.serviceWorker.startMessages();
    registration.active.postMessage('run');
  }});
  const audio = new OfflineAudioContext(1, 128, 44100);
  await audio.audioWorklet.addModule('/workers/audio.js');
  const node = new AudioWorkletNode(audio, 'reb-audio');
  got.audio = await answer(node.port, () => {{ node.connect(audio.destination); audio.startRendering(); }});
  if (CSS.paintWorklet) await CSS.paintWorklet.addModule('/workers/paint.js');
  await REB.sleep(1500);
  got.paint = CSS.paintWorklet ? got.page : null;
  return got;
}});
</script>""")


def site(source: str) -> dict:
    """protocol/native-js-dispatch-v1.md, Site file: the `switch` of one script."""
    raw = source.encode()
    offset = source.index("switch (")
    return {"anchor_offset": offset, "artifact_id": "1", "artifact_sha256": hashlib.sha256(raw).hexdigest(),
            "byte_offset": len(source[:offset].encode()), "shape": "switch",
            "source_length": len(source.encode("utf-16-le")) // 2,
            "source_sha256": hashlib.sha256(source.encode("utf-16-le")).hexdigest()}


def sites_text() -> str:
    return json.dumps({"sites": [site(SCRIPTS[name]) for name in SLOTS], "version": 1}, sort_keys=True,
                      separators=(",", ":"))


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/workers/index.html", INDEX)
    for name, source in SCRIPTS.items():
        fx.script(f"/workers/{name}.js", source)
    fx.script("/workers/nesting.js", NESTING)
    fx.script("/workers/importing.js", IMPORTING)
    return fx


@dataclass(frozen=True)
class Record:
    slot: int
    ordinal: int
    context: str
    owner: int
    realm: int
    thread: int
    process: int


def records(launched: Launched) -> list[Record]:
    found = []
    for event in launched.api.events("js_dispatch_observation"):
        payload = bytes.fromhex(event["payload"])
        found.append(Record(payload[6], int.from_bytes(payload[44:48], "little"), str(event.get("frame_id")),
                            int.from_bytes(payload[80:88], "little"), payload[88], event["thread_id"],
                            event["process_id"]))
    return found


def check(context: Context, launched: Launched, answers: dict) -> None:
    report = context.report
    log = launched.session.log_text
    report.check(ISSUE, "launch says workers are armed",
                 [] if "js_dispatch_workers=on" in log else ["the launch line does not say js_dispatch_workers=on"],
                 "js_dispatch_workers=on")
    found = records(launched)
    page_context = next((record.context for record in found if SLOTS[record.slot] == "page"), None)
    answer = answers["page"]
    for slot, name in enumerate(SLOTS):
        want = EXPECTED[name]
        mine = [record for record in found if record.slot == slot]
        by_context: dict[tuple, list[Record]] = {}
        for record in mine:
            by_context.setdefault((record.process, record.thread, record.context), []).append(record)
        if answers.get(name) is None:
            report.skipped(ISSUE, REALMS[want.realm] + f" ({name})", "this browser has no such realm")
            continue
        problems = [] if answers[name] == answer else [f"the {name} realm computed {answers[name]}, the page {answer}"]
        if {record.realm for record in mine} != {want.realm}:
            problems.append(f"{len(mine)} records of realms {sorted({record.realm for record in mine})}")
        if len(by_context) != want.contexts and not (name == "paint" and by_context):
            problems.append(f"{len(by_context)} contexts, expected {want.contexts}")
        for key, group in by_context.items():
            ordinals = sorted(record.ordinal for record in group)
            if ordinals != list(range(len(ordinals))) or len(ordinals) < STEPS:
                problems.append(f"context {key[2]} has ordinals {ordinals[:8]} over {len(ordinals)} records")
        if any((record.owner != 0) != want.owned for record in mine):
            problems.append(f"owners {sorted({record.owner for record in mine})}")
        if name != "page" and any(record.context in (page_context, "0", "None") for record in mine):
            problems.append("a record carries the page's own context")
        if want.owned and name != "nested" and any(str(record.owner) != page_context for record in mine):
            problems.append(f"the owner is not the page {page_context}: {sorted({record.owner for record in mine})}")
        if name == "nested" and any(str(record.owner) == page_context for record in mine):
            problems.append("the nested worker names the page as its owner, not the worker that made it")
        report.check(ISSUE, REALMS[want.realm] + f" ({name})", problems,
                     f"{len(mine)} records in {len(by_context)} context{'s' if len(by_context) != 1 else ''}, "
                     f"ordinals from 0, owner {'named' if want.owned else '0'}")
    summary = launched.api.summary()
    odd = [check.get("code") for code in ("js_dispatch_workers_unsupported", "js_dispatch_workers_unknown",
                                          "js_dispatch_sites_left_out", "sequence_gaps")
           for check in summary_checks(summary, code)]
    gaps = [str(check.get("reason")) for check in summary_checks(summary, "named_gap", category="vm")
            if str(check.get("reason")).startswith("native_js_dispatch")]
    report.check(ISSUE, "nothing left out", [f"summary checks {odd}"] * bool(odd) + [f"gaps {gaps}"] * bool(gaps),
                 "no site left out and no native_js_dispatch gap")


def run(context: Context) -> None:
    context.root.mkdir(parents=True, exist_ok=True)
    armed = Path(context.root).absolute() / "sites.json"
    armed.write_text(sites_text(), encoding="utf-8")
    with fixture().start() as fx:
        try:
            launched = context.start("session", fx, "/workers/index.html", [*FLAGS, "--js-dispatch-sites", str(armed)])
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            context.report.failed(ISSUE, "session start", str(error))
            return
        try:
            missing = fx.wait_beacons(["workers:ran"], 90)
            value = fx.beacon("workers:ran")
            if missing or not isinstance(value, dict) or not value.get("ok"):
                context.report.failed(ISSUE, "worker page", str(value))
                return
            time.sleep(3)
            check(context, launched, value["value"])
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, "worker records", f"{type(error).__name__}: {error}")
        finally:
            launched.close()
