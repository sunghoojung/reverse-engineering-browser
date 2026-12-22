# Twin runs: did capture change what the page did?

A page can time itself, notice that something slows it down, and take another
path. A capture of that page is then a faithful record of the wrong behavior.
Nothing inside the slowed run can tell: this tool compares two runs of one page
from the outside, one with capture low and one with it turned up.

It measures. It hides nothing from a page, and it needs a page you own or are
authorized to test ([SAFETY.md](../../SAFETY.md)). Loading a page several times
is more than passive observation allows.

## Compare two stored sessions

```sh
python3 tools/twin-runs.py LOW HIGH --control LOW2 --control LOW3 --control LOW4 \
  --clock '$.timings' --count '$.steps'
```

Each argument is a session directory (`session_dir` in the answer of a start).
The tool reads them through `origin-trace-backend` (`make origin-trace-backend`,
or `--backend PATH`), which keeps its usual derived indexes beside each store.
It needs Python 3.9 or newer and starts no browser.

- **LOW** keeps requests, scripts and request content and nothing else:
  `category_mask` 1280 (Network and Artifact) with `quiet`, `document_start` and
  `request_stacks` false. Its probes add nothing to what the page can time.
- **HIGH** is the capture you want to trust.
- **Controls** are more runs under exactly LOW's or HIGH's capture. What differs
  between two runs of one capture is the page's own variation. Give at least
  three. Without one the tool blames nothing on capture.

Start every run with `fresh_profile`, load the page the same way, and end the
session after the page's last request.

What is compared:

| Evidence | How |
| --- | --- |
| Requests | Method, host without its port, path; then status, query, response digest, order, and what was sent. A JSON body is compared field by field, any other body by its digest. If a run kept no request content, by method, host and type only |
| Scripts | The SHA-256 of every script V8 compiled, however it reached the page |
| Artifacts | The SHA-256 of JavaScript, Wasm and Canvas files. Files that describe the run instead of the page (stacks, header blocks, cookie lists) are named as not compared |

| Verdict | Exit | Meaning |
| --- | ---: | --- |
| `same` | 0 | No difference beyond what the controls also show |
| `differ` | 1 | These two runs differ in ways capture should not cause: the controls agree with each other here and this pair does not |
| `unproven` | 3 | The evidence does not decide it |

Exit 2 means a session could not be read. Each difference names the request's
root event (session, process, sequence, request) or the artifact, and a class:
`unexplained` makes the verdict `differ`; `expected` is one the controls show
too; `clock` is a field you named as a time; `unproven` has its reason beside
it. A run that lost records never proves that something is absent from it. A
changed number is `unproven` until you say what it is, because a slower page
reports other times: `--clock FIELD` for a time, `--count FIELD` for one that
must not change. Both take a JSON path and cover everything under it.

Read the notes before trusting `same`. They list what could not be judged. A
page that posts one opaque, encrypted body can take its other path without
changing anything this tool sees, except that the body differs, as it does in
every run. `--json` prints the whole report (`reb-twin-runs-v1`). It holds
hosts, paths, JSON field names, digests and ratios of numbers, never a value
from a body.

`compare_evidence_packages` does not answer this. It matches records on their
full session, process and sequence key, so two sessions never share a row; its
packages omit the capture configuration and every body; and it has no notion of
a control run.

## Measure what capture costs a page

```sh
export REB_BRAVE_BINARY="/path/to/Brave Browser Development"
export REB_ORIGIN_TRACE_APP="/path/to/Origin Trace.app"
make broker artifact-receiver heap-snapshot decoder recorder recording-verify origin-trace-backend
python3 tools/check-twin-runs.py --runs 5 --output /absolute/new/directory
```

This serves the owned page of [`fixture.py`](fixture.py) on loopback, opens it
once per run in a fresh session of each configuration, and prints the token,
steps and times the server received, with ratios to the first configuration.
The page runs one small program through a JavaScript `switch` and through a Wasm
`br_table`, and times both beside a loop that dispatches nothing. It also times
100,020 calls of a small Wasm function from JavaScript (`calls`, what entering
Wasm costs) and the same Wasm interpreter in a dedicated worker (`worker`).
`/twin/watchful.html` is the positive control: it takes a decoy path when either
interpreter takes over ten times as long as the plain loop. The command then
judges every stored run against the `content` row and exits 1 if a verdict
contradicts what the server saw. Sessions stay in `--output`, about 170 MB for
each `dispatch` run.

[`configurations.json`](configurations.json) lists the captures, lowest first; a
new mode is one more row, and `--configurations FILE` takes another list.
`complete` is there already. A Brave without the recorder refuses to start it,
and the check says `UNAVAILABLE` and goes on. It needs a Brave built with V8
patches `0028` to `0031` and Chromium patch `0072`, and nothing else changes.

### Measured on the v0.6.0 Brave

2026-12-21, an Apple silicon Mac that was also building other work, ten runs of
each configuration (five of each page). Medians in ms by `performance.now()` with
the lowest and highest, and the ratio to no session at all. Each interpreter runs
100,020 steps.

| Capture | Plain loop | JavaScript `switch` | Wasm `br_table` | Right token | Control page took its decoy path |
| --- | --- | --- | --- | --- | --- |
| `none` | 1.64 (1.35 to 5.61), x1.0 | 3.41 (2.38 to 8.96), x1.0 | 0.51 (0.48 to 6.65), x1.0 | 5 of 5 | 0 of 5 |
| `floor` | 1.51 (1.35 to 1.68), x0.9 | 2.83 (2.44 to 8.40), x0.8 | 0.48 (0.45 to 0.82), x1.0 | 5 of 5 | 0 of 5 |
| `metadata` | 1.44 (1.32 to 1.84), x0.9 | 2.77 (2.35 to 4.04), x0.8 | 0.47 (0.43 to 0.79), x0.9 | 5 of 5 | 0 of 5 |
| `content` | 1.53 (1.11 to 2.14), x0.9 | 3.63 (2.44 to 13.58), x1.1 | 0.51 (0.40 to 0.92), x1.0 | 5 of 5 | 0 of 5 |
| `no-wasm` | 1.49 (1.29 to 1.95), x0.9 | 3.31 (2.75 to 8.30), x1.0 | 0.55 (0.45 to 0.79), x1.1 | 5 of 5 | 0 of 5 |
| `default` | 1.41 (1.29 to 2.10), x0.9 | 3.02 (2.31 to 7.59), x0.9 | 109.81 (100.73 to 143.99), x215.3 | 5 of 5 | 5 of 5 |
| `dispatch` | 1.49 (1.31 to 1.89), x0.9 | 34.73 (29.00 to 45.56), x10.2 | 251.66 (216.72 to 277.44), x493.5 | 5 of 5 | 5 of 5 |

- No capture changed what the ordinary page computed, sent or loaded.
- Up to `content`, and with the default minus Wasm sampling (`no-wasm`), the
  medians stay within 1.2 times those of no session, inside the spread between runs.
- The default's Wasm sampling costs about 1 microsecond for every `br_table`
  step, sampled or not. A page that times a Wasm interpreter sees that at once,
  and the control page took its decoy path in every such run.
  [The v0.6.1 Brave](#measured-on-the-v061-brave) removed most of that.
- Arming a JavaScript `switch` costs about 0.3 microseconds a step, for the armed
  function only. The plain loop stays as fast.
- `dispatch` runs lost 8 to 20 percent of the JavaScript dispatch records in a
  full queue. The session says so, and no request or script record was among
  them.
- The judge was checked against what the server received. In a second set of 40
  new sessions, run after its rules were settled, no verdict was wrong. With
  fewer than four controls and no `--clock`, it answered `unproven` more often,
  never the wrong verdict.

The two loops added later the same day, five more runs of each configuration on
the ordinary page:

| Capture | Wasm `br_table` | 100,020 calls from JavaScript | Wasm `br_table` in a worker |
| --- | --- | --- | --- |
| `none` | 0.55 (0.45 to 2.35), x1.0 | 23.30 (19.71 to 34.98), x1.0 | 0.10 (0.08 to 0.14), x1.0 |
| `content` | 0.48 (0.39 to 0.83), x0.9 | 23.09 (18.57 to 25.11), x1.0 | 0.12 (0.09 to 0.14), x1.1 |
| `no-wasm` | 0.52 (0.47 to 0.57), x0.9 | 24.04 (22.81 to 25.59), x1.0 | 0.12 (0.12 to 0.12), x1.2 |
| `default` | 118.72 (118.09 to 128.13), x215.9 | 111.08 (106.23 to 115.58), x4.8 | 85.21 (83.42 to 90.58), x811.5 |

- Entering a Wasm function costs about 0.9 microseconds more under the default,
  also when nothing in it is sampled.
- A worker pays for every step although nothing of a worker is recorded. Its
  uncaptured time is below the main thread's because V8 has optimized the module
  by then. The dispatch flags keep Wasm in the baseline compiler, which takes
  about twice as long for this loop.
- The watchful page took its decoy path in five of five `default` runs and in no
  other. All 40 verdicts agreed with what the server received.

### Measured on the v0.6.1 Brave

2026-12-22, the release ZIP on the same Mac, five runs of each configuration on
each page. V8 patches `0037` and `0041` and Chromium patch `0074` removed the
work capture did for steps it does not keep
([the contract](../../protocol/native-wasm-dispatch-v1.md#cost-of-an-execution-that-is-not-kept)),
and the browser is built without V8's debug checks, which is why the rows
without capture are faster too.

| Capture | Plain loop | JavaScript `switch` | Wasm `br_table` | 100,020 calls from JavaScript | Wasm `br_table` in a worker |
| --- | --- | --- | --- | --- | --- |
| `none` | 0.79 (0.76 to 0.94), x1.0 | 1.46 (1.26 to 3.08), x1.0 | 0.26 (0.23 to 0.28), x1.0 | 1.29 (1.24 to 1.43), x1.0 | 0.09 (0.07 to 0.18), x1.0 |
| `content` | 0.82 (0.76 to 0.89), x1.0 | 1.26 (1.17 to 1.61), x0.9 | 0.24 (0.23 to 0.27), x0.9 | 1.30 (1.28 to 1.33), x1.0 | 0.07 (0.07 to 0.07), x0.8 |
| `no-wasm` | 0.82 (0.76 to 0.90), x1.0 | 1.21 (1.19 to 1.32), x0.8 | 0.25 (0.23 to 0.29), x1.0 | 1.28 (1.25 to 1.41), x1.0 | 0.07 (0.07 to 0.12), x0.8 |
| `default` | 0.77 (0.74 to 0.94), x1.0 | 1.14 (1.06 to 2.35), x0.8 | 0.35 (0.34 to 0.41), x1.4 | 1.27 (1.23 to 1.37), x1.0 | 0.18 (0.18 to 0.21), x2.2 |

- The default's Wasm sampling adds about 0.1 ms to each of the two `br_table`
  loops: V8's baseline compiler and the about 97 full-price steps at the start
  of each one-second window. The calls cost what they cost without sampling.
- The watchful page took its open path in all 20 runs, the token was right in all
  40, and the judge said `same` for `default` and `no-wasm` on both pages, which
  is what the server saw.
- The `floor`, `metadata`, `dispatch` and `complete` rows were not run again on
  this build. The `dispatch` row, `--wasm-every-record` and a guest adapter keep
  the full price for every Wasm step, by design.

To check a later build, run:

```sh
python3 tools/check-twin-runs.py --runs 5 --only none,content,no-wasm,default --output DIR
```

The medians of `/twin/index.html` say which part broke:

| Loop | Good | If it is not |
| --- | --- | --- |
| `wasm` | `default` under 2 ms | About 100 ms: no step is skipped (`0037`, or the renderer never asks) |
| `calls` | `default` at most 10 ms more than `no-wasm` | About 90 more: function entries call the runtime again (`0041`) |
| `worker` | `default` under 2 ms | About 80 ms while `wasm` is fast: the worker's scope gap was not stored, or its skip does not hold (`0041`) |

On `/twin/watchful.html` the `default` row must say `path open` in five of five
runs, and the judge `same` for both pages. If `path decoy` remains, capture still
changes what such a page does. If only the times are good and a verdict is
`differ`, read the difference it names before blaming capture. The limits are in
milliseconds because the fixed costs above are a large ratio of 0.1 ms.

## Checks without a browser

`check-twin-runs-test.py` (part of `make lint`) runs the page in Node.js against
a Python model of its program and gives the judge each kind of difference.
`check-twin-runs-stored.py` (part of `make e2e`) judges sessions written by the
real broker and read through the real backend.
