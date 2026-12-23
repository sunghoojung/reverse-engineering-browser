"""Pages that time what capture costs a page's calls into the browser, and their driver.

`/twin/dom.html` times single calls (attribute and property reads, methods,
writes, new elements, a WeakMap keyed by elements) on 100, 2,000 and 40,000
elements, each size of another interface, and says microseconds per call.
`/twin/whole.html` times larger work in milliseconds: 20,000 elements built and
read, a VM in JavaScript as a `switch` and as a table of handlers, and a 2.5 MB
bundle in the shape obfuscators give one. See README.md, "Measure what a call
into the browser costs".
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import time

from first_recording_bundle import make_bundle
from live_acceptance.fixture import Fixture, text_response
from live_acceptance.pages import document
from twin_runs import fixture as twin
from twin_runs.live import CONFIGURATIONS, REPORT, Outcome, run

DOM, WHOLE = "/twin/dom.html", "/twin/whole.html"
STATES = ("none", "default", "light", "complete")
# Elements, and a tag whose interface no other size uses: the browser makes the
# elements of one interface from one object.
SIZES = ((100, "span"), (2000, "p"), (40000, "i"))
# What one turn of a loop does with the element `e`.
CALLS = {
    "no call": "e.length",
    "textContent": "e.textContent",
    "id": "e.id",
    "dataset.x": "e.dataset.x",
    "parentNode": "e.parentNode",
    "nextElementSibling": "e.nextElementSibling",
    "getAttribute": "e.getAttribute('title')",
    "hasAttribute": "e.hasAttribute('title')",
    "matches": "e.matches('.row')",
    "classList.contains": "e.classList.contains('row')",
    "getElementById": "document.getElementById(ids[at])",
    "className =": "e.className = 'row'",
    "setAttribute": "e.setAttribute('data-x', '7')",
    "createElement": "document.createElement(tag)",
    "WeakMap.get": "map.get(e)",
}

DOM_SCRIPT = """\
const SIZES = %(sizes)s, WARM_MS = 15, TIMED_MS = %(timed)d;
// The elements are visited out of order: a loop the clock ends early then saw a
// fair sample of them. 7919 is a prime that divides no size.
const CALLS = {%(calls)s};
let kept;
function perCall(call, elements, ids, tag, map) {
  call(elements, ids, tag, map, WARM_MS);
  return call(elements, ids, tag, map, TIMED_MS);
}
(async () => {
  const calls = {};
  for (const [size, tag] of SIZES) {
    const box = document.createElement('div');
    let html = '';
    for (let i = 0; i < size; i++) {
      html += `<${tag} id="${tag}-number-${i}" class="row" title="a title of its own" data-x="${i %% 10}">${i}</${tag}>`;
    }
    box.innerHTML = html;
    document.body.append(box);
    const elements = [...box.children], ids = elements.map(element => element.id), map = new WeakMap();
    let start = performance.now();
    for (let i = 0; i < size; i++) map.set(elements[i], i);
    calls[size] = {'WeakMap.set': (performance.now() - start) * 1000 / size};
    for (const name in CALLS) calls[size][name] = perCall(CALLS[name], elements, ids, tag, map);
    // Leaves the document, not the memory: a page keeps what it has made.
    box.remove();
  }
  await fetch('/twin/report', {method: 'POST', body: JSON.stringify({calls, token: 'calls'})});
})().catch(error => fetch('/twin/report', {method: 'POST', body: JSON.stringify({error: String(error)})}));
"""

LOOP = """
  %(name)s: (elements, ids, tag, map, limit) => {
    const start = performance.now(), size = elements.length;
    let at = 0, calls = 0, now;
    do {
      for (let i = 0; i < 100; i++) {
        at = (at + 7919) %% size;
        const e = elements[at];
        kept = %(call)s;
      }
      calls += 100;
      now = performance.now();
    } while (now - start < limit);
    return (now - start) * 1000 / calls;
  }"""

WHOLE_HEAD = """\
<script src="/twin/vm.js"></script>
<script>
const ms = {}, seed = 4711;
let began, token = 0;
function step(hash, value) { return (hash * 31 + value) % 1000003; }
function begin() { began = performance.now(); }
function done(name) { ms[name] = performance.now() - began; }
function answer(value) { token = step(token, value); }
</script>
"""

WHOLE_BODY = """\
<ul id="list"></ul>
<script>
begin();
const list = document.getElementById('list');
for (let i = 0; i < 20000; i++) {
  const item = document.createElement('li');
  item.className = i % 2 ? 'odd' : 'even';
  item.dataset.index = String(i);
  item.textContent = `entry number ${i}`;
  list.append(item);
}
done('build 20,000');
begin();
for (const item of list.querySelectorAll('li')) {
  token = step(token, Number(item.dataset.index) + item.textContent.length + item.className.length);
}
done('read 20,000');
const program = %(program)s;
begin();
for (let i = 0; i < 40; i++) token = step(token, runSwitch(program, token, 1000, {steps: 0}) >>> 0);
done('switch VM');
// The same program with one function for each instruction.
const state = {pc: 0, a: 0, b: 0, n: 0}, handlers = [
  (s, operand) => { s.a = (s.a + operand) | 0; s.pc += 2; },
  (s, operand) => { s.a ^= s.a >>> operand; s.pc += 2; },
  (s, operand) => { s.a = Math.imul(s.a, operand); s.pc += 2; },
  (s, operand) => { s.b ^= s.a; s.b = (s.b << operand) | (s.b >>> (32 - operand)); s.pc += 2; },
  (s, operand) => { s.n--; s.pc = s.n > 0 ? operand * 2 : s.pc + 2; },
  s => { s.pc = -1; },
];
begin();
for (let i = 0; i < 40; i++) {
  Object.assign(state, {pc: 0, a: token | 0, b: 0, n: 1000});
  while (state.pc >= 0) handlers[program[state.pc]](state, program[state.pc + 1]);
  token = step(token, state.b >>> 0);
}
done('handler VM');
begin();
</script>
<script src="/twin/bundle.js"></script>
<script>
done('bundle');
fetch('/twin/report', {method: 'POST', body: JSON.stringify({ms, token})});
</script>
"""


def dom_page(timed_ms: int) -> str:
    loops = ",".join(LOOP % {"name": json.dumps(name), "call": call} for name, call in CALLS.items())
    script = DOM_SCRIPT % {"sizes": json.dumps(SIZES), "timed": timed_ms, "calls": loops}
    return document("calls into the browser", f"<body>\n<script>\n{script}</script>")


def whole_page() -> str:
    program = json.dumps([word for instruction in twin.PROGRAM for word in instruction])
    head = '<link rel="preload" as="script" href="/twin/bundle.js">\n'
    return document("work as a whole", WHOLE_HEAD + WHOLE_BODY.replace("%(program)s", program), head)


def build(timed_ms: int = 60) -> Fixture:
    fixture = Fixture()
    # The random numbers the bundle picks would change the token.
    bundle = make_bundle().replace("Math.random()", "0.5")
    fixture.page(DOM, dom_page(timed_ms), twin.ISOLATED)
    fixture.page(WHOLE, whole_page(), twin.ISOLATED)
    fixture.script("/twin/vm.js", twin.VM_SOURCE)
    fixture.script("/twin/bundle.js", bundle)
    fixture.route(REPORT, lambda _request: text_response("ok", "text/plain"))
    return fixture


def rows(report: dict) -> dict[tuple[str, str], float]:
    """Every time of one report by (what, how many elements), in the page's order."""
    found = {}
    for size, calls in (report.get("calls") or {}).items():
        found.update({(name, f"{int(size):,}"): value for name, value in calls.items()})
    found.update({(name, "ms"): value for name, value in (report.get("ms") or {}).items()})
    return found


def table(outcomes: list[Outcome], path: str) -> list[str]:
    """One line per time, one column per state and browser: the median, and the ratio to the first column."""
    columns: dict[str, list[dict]] = {}
    for outcome in outcomes:
        if outcome.path == path and not outcome.error:
            columns.setdefault(outcome.configuration, []).append(rows(outcome.report))
    if not columns:
        return [f"{path}: no run"]
    unit = "us per call" if path == DOM else "ms"
    lines = [f"{path}: medians in {unit}, and the ratio to {next(iter(columns))}",
             "| What | Elements | " + " | ".join(f"{name} (n={len(found)})" for name, found in columns.items()) + " |",
             "| --- | --- |" + " ---: |" * len(columns)]
    for key in next(iter(columns.values()))[0]:
        medians = [statistics.median(found[key] for found in runs) for runs in columns.values()]
        cells = [f"{value:.3g}" + (f" (x{value / max(medians[0], 1e-6):.2f})" if index else "")
                 for index, value in enumerate(medians)]
        lines.append(f"| `{key[0]}` | {key[1] if key[1] != 'ms' else ''} | " + " | ".join(cells) + " |")
    return lines


def settle(directory: Path, seconds: float = 600) -> None:
    """Waits until no process of the session runs: its launcher verifies the recording after the end."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        listed = subprocess.run(["ps", "-axww", "-o", "command="], capture_output=True, text=True, check=False)
        if str(directory) not in listed.stdout:
            return
        time.sleep(0.5)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="measure-dom-cost.py",
                                     description="Time a page's calls into the browser under several captures.")
    parser.add_argument("--reb-api", type=Path, default=Path("apps/origin-trace-backend/target/debug/reb-api"))
    parser.add_argument("--brave", action="append", required=True, metavar="[NAME=]EXECUTABLE",
                        help="the Brave Browser Development executable; repeat it with names to compare builds")
    parser.add_argument("--configurations", type=Path, default=CONFIGURATIONS)
    parser.add_argument("--only", type=lambda text: text.split(","), default=list(STATES),
                        help=f"comma-separated configuration names (default {','.join(STATES)})")
    parser.add_argument("--runs", type=int, default=5, help="runs of each state, browser and page (default 5)")
    parser.add_argument("--pages", type=lambda text: [f"/twin/{name}.html" for name in text.split(",")],
                        default=[DOM, WHOLE], help="dom, whole or both (default dom,whole)")
    parser.add_argument("--timed-ms", type=int, default=60, help="how long each call is timed (default 60)")
    parser.add_argument("--keep", action="store_true", help="keep the sessions; a complete one takes gigabytes")
    parser.add_argument("--output", type=Path, required=True, help="a new directory for results.json")
    args = parser.parse_args(argv)
    browsers = [(name, Path(path).expanduser().absolute()) if path else ("", Path(name).expanduser().absolute())
                for name, _, path in (each.partition("=") for each in args.brave)]
    for _, path in browsers:
        if not path.is_file():
            print(f"UNAVAILABLE: no browser at {path}", file=sys.stderr)
            return 2
    known = {each["name"]: each for each in json.loads(args.configurations.read_text())}
    if missing := [name for name in args.only if name not in known]:
        print(f"ERROR: no configuration {', '.join(missing)}", file=sys.stderr)
        return 2
    args.output = args.output.absolute()
    args.output.mkdir(parents=True)
    outcomes: list[Outcome] = []
    fixture = build(args.timed_ms).start()
    try:
        # Interleaved, so a slow minute on this Mac touches every state.
        for index in range(args.runs):
            for path in args.pages:
                for state in args.only:
                    for name, args.brave in browsers:
                        outcome = run(known[state], path, index, fixture, args)
                        outcome.configuration = f"{state} {name}".strip()
                        outcomes.append(outcome)
                        print(f"RUN {outcome.configuration} {path} {index}: "
                              f"{outcome.error or outcome.report['token']}", flush=True)
                        if outcome.session_directory:
                            settle(Path(outcome.session_directory))
                            if not args.keep:
                                shutil.rmtree(outcome.session_directory, ignore_errors=True)
                        (args.output / "results.json").write_text(json.dumps([vars(o) for o in outcomes], indent=1))
    finally:
        fixture.stop()
    for path in args.pages:
        print("\n".join(table(outcomes, path)), flush=True)
    failed = [outcome for outcome in outcomes if outcome.error]
    # Capture must not change what a page computes, whatever it costs.
    tokens = {path: {o.report["token"] for o in outcomes if o.path == path and not o.error} for path in args.pages}
    changed = [path for path, found in tokens.items() if len(found) > 1]
    print(f"RESULT {len(outcomes)} runs, {len(failed)} failed"
          + "".join(f", {path} computed {len(tokens[path])} different answers" for path in changed))
    return 1 if failed or changed else 0
