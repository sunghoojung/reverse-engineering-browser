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
make broker artifact-receiver decoder recorder recording-verify origin-trace-backend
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

## Measure what a call into the browser costs

```sh
make broker artifact-receiver decoder recorder recording-verify origin-trace-backend
python3 tools/measure-dom-cost.py --brave "$REB_BRAVE_BINARY" --runs 5 --output /absolute/new/directory
```

Every read of `element.id` leaves the page's JavaScript and calls the browser, and a
recording stores what comes back. This times such calls on two owned pages of
[`dom.py`](dom.py), in four states: no session, an ordinary one, a light recording and
a complete one. `/twin/dom.html` times single calls among 100, 2,000 and 40,000
elements of one kind. `/twin/whole.html` times work as a whole. Give `--brave
before=PATH --brave after=PATH` to compare two builds: the runs take turns, so a busy
minute touches all of them. The command prints medians and their ratio to the first
column, and exits 1 when a run failed or a page computed something else under capture. A
complete recording takes some gigabytes for a moment; each session is deleted after its
run, unless `--keep` is given.

### Measured before and after V8 patch 0049

2026-12-23, component builds of the v0.6.2 sources without and with the patch, on an Apple
silicon Mac that was busy with other work, which no measure here is free of. Medians of
five runs of the calls and four of the work as a whole. Microseconds for one call, among
100 / 2,000 / 40,000 elements:

| Call | No session | Ordinary session | Light before | Light now | Complete before | Complete now |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `textContent` | 0.092 / 0.11 / 15 | 0.071 / 0.074 / 14.7 | 0.78 / 5.13 / 91.3 | 0.26 / 0.27 / 10.7 | 0.82 / 5.39 / 92.7 | 0.27 / 0.29 / 11.1 |
| `id` | 0.032 / 0.048 / 0.40 | 0.028 / 0.033 / 0.27 | 0.79 / 5.22 / 84.9 | 0.21 / 0.25 / 1.05 | 0.88 / 5.09 / 82.8 | 0.23 / 0.27 / 1.04 |
| `dataset.x` | 0.23 / 0.26 / 0.77 | 0.18 / 0.19 / 0.46 | 2.08 / 24.4 / 138 | 0.58 / 0.62 / 1.26 | 2.64 / 23.6 / 118 | 0.58 / 0.62 / 1.42 |
| `nextElementSibling` | 0.053 / 0.064 / 0.22 | 0.043 / 0.044 / 0.11 | 1.06 / 9.73 / 209 | 0.24 / 0.26 / 0.40 | 1.17 / 9.50 / 163 | 0.27 / 0.28 / 0.41 |
| `getAttribute` | 0.13 / 0.13 / 0.38 | 0.11 / 0.098 / 0.25 | 0.85 / 5.14 / 103 | 0.35 / 0.33 / 0.60 | 0.88 / 5.25 / 81.7 | 0.35 / 0.37 / 0.65 |
| `classList.contains` | 0.078 / 0.087 / 0.32 | 0.062 / 0.063 / 0.16 | 2.07 / 33.2 / 146 | 0.49 / 0.48 / 1.01 | 2.00 / 31.8 / 116 | 0.49 / 0.49 / 1.01 |
| `className =` | 0.067 / 0.074 / 0.40 | 0.062 / 0.065 / 0.28 | 0.77 / 5.08 / 84.3 | 0.26 / 0.26 / 0.53 | 0.78 / 5.15 / 81.5 | 0.26 / 0.27 / 0.57 |
| `setAttribute` | 1.32 / 1.32 / 2.24 | 1.14 / 1.16 / 1.62 | 2.04 / 6.48 / 86.8 | 1.44 / 1.46 / 1.86 | 2.05 / 6.51 / 82.3 | 1.44 / 1.39 / 1.98 |
| `createElement` | 0.46 / 0.47 / 0.45 | 0.31 / 0.36 / 0.34 | 31.6 / 60.2 / 417 | 1.12 / 0.96 / 1.78 | 30.1 / 69.9 / 425 | 1.12 / 0.98 / 1.09 |
| `WeakMap.get` | 0.014 / 0.014 / 0.029 | 0.01 / 0.011 / 0.019 | 0.062 / 0.84 / 16.5 | 0.015 / 0.016 / 0.023 | 0.094 / 0.85 / 18.1 | 0.049 / 0.047 / 0.057 |

The work as a whole, and the median of the ratios to no session within each run:

| Work | No session | Ordinary session | Light before | Light now | Complete before | Complete now |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| build 20,000 elements | 69.3 ms | 66.6 ms (x0.94) | 10,968 ms (x130) | 157 ms (x1.72) | 11,180 ms (x133) | 177 ms (x1.82) |
| read those | 261 ms | 261 ms (x0.96) | 6,257 ms (x21) | 368 ms (x1.15) | 6,480 ms (x22) | 385 ms (x1.18) |
| a VM as a `switch` | 6.17 ms | 6.01 ms (x0.97) | 7.78 ms (x1.50) | 8.53 ms (x1.15) | 17 ms (x2.49) | 21.2 ms (x3.82) |
| a VM as a table of handlers | 5.34 ms | 5.94 ms (x1.15) | 5.82 ms (x0.95) | 3.85 ms (x0.81) | 72.6 ms (x16) | 84.4 ms (x16) |
| a 2.5 MB obfuscated bundle | 1,128 ms | 1,290 ms (x1.10) | 16,886 ms (x12) | 1,489 ms (x1.00) | 17,308 ms (x12) | 2,139 ms (x1.44) |

- Before the patch a recorded call cost more the more elements of its kind the page had,
  and making an element most of all. Now it adds about 0.2 microseconds to a read (0.4
  to `dataset.x` and `classList.contains`, which are two calls) and 0.5 to 0.8 to a new
  element, among 100 elements or 2,000. Among 40,000 the elements no longer fit the
  processor's caches: calls without a recording take longer too, and a recorded one adds
  up to 1.4.
- A complete recording costs what a light one does for each call. What it adds is the steps
  of the page's own code, so both VMs are as slow in it as before.
- An ordinary session costs these pages next to nothing. Compared within each run, the
  median ratios to no session are 0.85 to 1.06 for everything but `className =`, which
  takes 1.13 to 1.17 times as long among 100 and 2,000 elements.
- Building elements is where a recording still shows most: each of the 20,000 is made,
  named and appended by some seven calls that do little else, and the page takes twice as
  long. Five more runs of the patched browser alone, on a busier Mac, gave x2.05 for
  building, x1.19 for reading and x1.10 for the bundle in a light recording, and x2.15,
  x1.11 and x1.12 in a complete one.
- The VMs run for a few milliseconds here, and that time varied by a factor of three and
  more between runs of one state. These rows show no difference below that.
- `textContent` among 40,000 elements is slow without a session as well. Each call returns
  a new string, and most of the time goes into their memory.

## Checks without a browser

`check-twin-runs-test.py` (part of `make lint`) runs the page in Node.js against
a Python model of its program and gives the judge each kind of difference.
`check-twin-runs-stored.py` (part of `make e2e`) judges sessions written by the
real broker and read through the real backend.
