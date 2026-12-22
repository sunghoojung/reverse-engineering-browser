"""A page whose Wasm modules outrun the browser is named, not flooded with gaps (#561, #572).

A renderer may have 256 MiB of modules, sources and buffers on their way to the
browser. This page keeps loading modules that together are far larger while a
hot loop runs through one of them, so the credit is short again and again. The
shortage must be named at most once for each stream and sample window, never once
for each execution, and must leave no hole in the session's numbers.
"""

from __future__ import annotations

from live_acceptance.binary import _name, _uleb, wasm_dispatch
from live_acceptance.fixture import Fixture, bytes_response, payload
from live_acceptance.pages import document
from live_acceptance.posts import sequence_gaps
from live_acceptance.run import Options, Run

ISSUE = "#572"
NAME = "backlog"
ROUNDS = 2
ROUND_MODULES = 45
# Chromium refuses to compile a larger one on the main thread.
MODULE_BYTES = 7 * 1024 * 1024
KEPT = 10
ROUND_LOOP_MS = 5_000
# One window a second, and a reset or a turnover can open one more.
WINDOWS = ROUNDS * (ROUND_LOOP_MS // 1000 + 3)

INDEX = document("module backlog", f"""<script>
REB.run('backlog:loop', async () => {{
  const base = new Uint8Array(await (await fetch('/backlog/base.wasm')).arrayBuffer());
  let calls = 0, loaded = 0;
  for (let round = 0; round < {ROUNDS}; round++) {{
    // One task loads more bytes than the credit holds, then runs the last modules, which found it spent.
    const kept = [];
    for (let index = 0; index < {ROUND_MODULES}; index++) {{
      // Each module differs in its last bytes, so every one is new to the store.
      const copy = base.slice();
      new DataView(copy.buffer).setUint32(copy.length - 4, ++loaded, true);
      kept.push(new WebAssembly.Instance(new WebAssembly.Module(copy)));
      if (kept.length > {KEPT}) kept.shift();
    }}
    const end = performance.now() + {ROUND_LOOP_MS};
    while (performance.now() < end) {{
      for (const instance of kept) for (let at = 0; at < 200; at++) calls += instance.exports.pick(at & 3) ? 1 : 0;
    }}
    await REB.sleep(1000);
  }}
  return {{calls, modules: loaded}};
}});
</script>""")

def module() -> bytes:
    filler = _name("reb-backlog") + payload("backlog", MODULE_BYTES - 4) + b"\0\0\0\0"
    return wasm_dispatch() + b"\x00" + _uleb(len(filler)) + filler


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/backlog/index.html", INDEX)
    fx.route("/backlog/base.wasm", lambda _r: bytes_response(module(), "application/wasm"))


def drive(run: Run) -> None:
    run.open("/backlog/index.html")
    run.wait(ISSUE, ["backlog:loop"], 120)


def reason(event: dict) -> str:
    return bytes.fromhex(event.get("payload") or "").rstrip(b"\0").decode("utf-8", "replace")


def verify(run: Run) -> None:
    ok, value = run.result("backlog:loop")
    if not ok or not isinstance(value, dict):
        run.report.failed(ISSUE, "module backlog page", str(value))
        return
    counts: dict[str, int] = {}
    for event in run.api.events("gap", category="vm"):
        name = reason(event)
        if name.endswith("_module_backlog"):
            counts[name] = counts.get(name, 0) + 1
    problems = sequence_gaps(run)
    if "native_wasm_module_backlog" in counts:
        problems.append(f"{counts['native_wasm_module_backlog']} gaps in the form of the builds through v0.6.0")
    if not counts:
        problems.append(f"no module backlog in {value['modules']} modules of {MODULE_BYTES >> 20} MiB: "
                        "the page did not fill the credit, so nothing was checked")
    problems += [f"{count} {name} gaps in about {WINDOWS} windows" for name, count in counts.items() if count > WINDOWS]
    run.report.check(ISSUE, "module backlog named once a window", problems,
                     f"{value['calls']:,} calls in {value['modules']} modules left "
                     + ", ".join(f"{count} {name}" for name, count in sorted(counts.items()))
                     + " and no hole in the numbers")
