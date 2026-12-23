"""Runtime buffers: one snapshot of what a task left, and a name for every view it lost.

Each case is a script of its own that holds a small interpreter loop, because
the renderer keeps buffers only of scripts with such a structure. `grow` does
what a QuickJS debug build does in its first task: it grows its Wasm memory nine
times and makes three views each time, so only the views of the last memory are
alive when the task ends. `detach` gives a buffer to a worker in the task that
made it, `repeat` makes the same content five times, and `label` runs under a
`sourceURL` name the page chose, which must not be stored.
"""

from __future__ import annotations

from collections import Counter
import json
from pathlib import Path

from live_acceptance.backlog import reason
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "Runtime buffers"
NAME = "buffers"
GROWS = 9
REPEATS = 5
LABEL = "reb-page-chosen-label"

# The structure the renderer's scan looks for: a loop that reads an opcode from
# an indexed array at an instruction pointer and branches on it.
LOOP = """
function interpret(bytecode) {
  let instructionPointer = 0, state = 0;
  while (true) {
    switch (bytecode[instructionPointer++]) {
      case 1: state += bytecode[instructionPointer++]; break;
      case 2: state ^= 85; break;
      case 3: state = state * 31 | 0; break;
      case 4: state -= 1; break;
      default: return state;
    }
  }
}
"""

GROW = LOOP + f"""
globalThis.grown = [];
const memory = new WebAssembly.Memory({{initial: 1, maximum: 32}});
for (let step = 0; step <= {GROWS}; step++) {{
  if (step) memory.grow(1);
  globalThis.grown = [new Uint8Array(memory.buffer), new Uint16Array(memory.buffer), new Uint32Array(memory.buffer)];
  globalThis.dead = [...(globalThis.dead || []), ...globalThis.grown];
}}
for (let at = 0; at < globalThis.grown[0].length; at++) globalThis.grown[0][at] = (at * 7 + (at >> 8)) & 255;
globalThis.grown[0].set([1, 5, 2, 0]);
interpret(globalThis.grown[0]);
"""

DETACH = LOOP + """
const given = new ArrayBuffer(4096);
new Uint8Array(given).fill(9);
interpret(new Uint8Array(given.slice(0, 64)));
const taker = new Worker(URL.createObjectURL(new Blob(['onmessage = e => postMessage(e.data.byteLength)'])));
globalThis.taken = new Promise(resolve => { taker.onmessage = event => resolve(event.data); });
taker.postMessage(given, [given]);
"""

REPEAT = LOOP + f"""
globalThis.kept = [];
for (let round = 0; round < {REPEATS}; round++) {{
  const copy = new Uint8Array(512);
  for (let at = 0; at < copy.length; at++) copy[at] = (at * 13 + 5) & 255;
  globalThis.kept.push(copy);
}}
interpret([1, 2, 0]);
"""

LABELLED = LOOP + f"""
globalThis.labelled = new Uint8Array(384);
for (let at = 0; at < 384; at++) globalThis.labelled[at] = (at * 11 + 3) & 255;
interpret([2, 0]);
//# sourceURL={LABEL}
"""

INDEX = document("runtime buffers", f"""<script>
globalThis.start = performance.now();
</script>
<script src="/buffers/grow.js"></script>
<script src="/buffers/detach.js"></script>
<script src="/buffers/repeat.js"></script>
<script>(0, eval)({json.dumps(LABELLED)});</script>
<script>
REB.run('buffers:made', async () => ({{
  grown: await REB.digest(globalThis.grown[0]),
  size: globalThis.grown[0].length,
  dead: globalThis.dead.filter(view => view.length === 0).length,
  taken: await globalThis.taken,
  repeated: await REB.digest(globalThis.kept[0]),
  labelled: await REB.digest(globalThis.labelled),
}}));
</script>""")


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/buffers/index.html", INDEX)
    fx.script("/buffers/grow.js", GROW)
    fx.script("/buffers/detach.js", DETACH)
    fx.script("/buffers/repeat.js", REPEAT)


def drive(run: Run) -> None:
    run.open("/buffers/index.html")
    run.wait(ISSUE, ["buffers:made"], 60)


def snapshots(run: Run, digest: str) -> list[dict]:
    return [artifact for artifact in run.api.artifacts(kind="bytecode_buffer") if artifact.get("sha256") == digest]


def omissions(run: Run) -> dict[str, int]:
    """Named artifact omissions of this page's tab, by reason.

    Another page of the session passes the byte bound on waiting buffers on
    purpose (backlog.py), so the session's totals say nothing about this one.
    """
    tab = run.tab_of("/buffers/index.html")
    return dict(Counter(reason(event) for event in run.api.events("artifact_capture_failed")
                        if tab and str(event.get("tab_id")) == tab))


def verify(run: Run) -> None:
    report = run.report
    ok, value = run.result("buffers:made")
    if not ok or not isinstance(value, dict):
        report.failed(ISSUE, "buffer page", str(value))
        return
    reasons = omissions(run)

    found = snapshots(run, value["grown"])
    dead = 3 * GROWS
    problems = [] if value["dead"] == dead else [f"{value['dead']} emptied views on the page, expected {dead}"]
    if len(found) != 1:
        problems.append(f"{len(found)} snapshots of the final memory, expected one")
    if not reasons.get("runtime_buffer_wasm_memory_grown"):
        problems.append(f"no runtime_buffer_wasm_memory_grown among {sorted(reasons)}")
    if "runtime_buffer_checkpoint_limit" in reasons:
        problems.append("runtime_buffer_checkpoint_limit: a dead view kept a live one out")
    report.check(ISSUE, "Wasm memory that grows in its first task", problems,
                 f"one snapshot of the final {value['size']:,} bytes; {dead} emptied views named, no limit reached")

    problems = [] if value["taken"] == 4096 else [f"the worker received {value['taken']} bytes"]
    if not reasons.get("runtime_buffer_detached"):
        problems.append(f"no runtime_buffer_detached among {sorted(reasons)}")
    report.check(ISSUE, "buffer transferred in the task that made it", problems, "named runtime_buffer_detached")

    found = snapshots(run, value["repeated"])
    report.check(ISSUE, "same content made again",
                 [] if len(found) == 1 else [f"{len(found)} snapshots of one content made {REPEATS} times"],
                 f"one snapshot for {REPEATS} buffers of the same content")

    found = snapshots(run, value["labelled"])
    problems = [] if len(found) == 1 else [f"{len(found)} snapshots of the labelled script's buffer, expected one"]
    for artifact in found:
        parent = run.api.artifact(artifact["parent_artifact_id"]) or {}
        for name, url in (("buffer", artifact.get("url")), ("script", parent.get("url"))):
            if not str(url).startswith("script://"):
                problems.append(f"the {name} is named {url!r}, expected script:// and the script's ID")
    # The stored source text holds the label, as V8 saw it. Nothing the capture wrote about it may.
    directory = Path(run.session.document["session_dir"])
    for path in (directory / "events.jsonl", directory / "artifacts" / "manifest.jsonl"):
        if LABEL in path.read_text(errors="replace"):
            problems.append(f"{path.name} holds the page's label")
    report.check(ISSUE, "script named only by its sourceURL", problems,
                 "its buffer is stored under script:// and its ID, and the label is in no record")
