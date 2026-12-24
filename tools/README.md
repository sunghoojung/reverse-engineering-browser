# Development Tools

This directory is for offline artifact inspectors, trace converters, schema generators, and test-data utilities.

Tools must consume the shared protocol or stored evidence. They should not create a second instrumentation path that disagrees with the browser and broker.

The [cookie browser import](../protocol/cookie-import-v1.md) has been removed:
the former CLI exits with an explicit refusal before reading input or launching
a browser. It has no CDP transport or fallback. Only bounded offline export
validation and name/value-free review remain. Run
`node tools/check-cookie-import.mjs` and
`python3 tools/check-cookie-import-terminal.py` for synthetic offline and
no-browser-launch refusal checks; browser acceptance is no longer supported.

Use `node tools/export-captured-client.mjs --input request.json --output project.zip`
with Node.js 22+ to export a reviewed, previously saved `reb-network-request-v1`
response (the retired `get_network_request` format) through
the existing Go/JavaScript client generator. Raw is the default;
`--mode redacted_copy` requests an explicit best-effort copy. This offline tool
never contacts a target or replaces an output. See
[client project export](../docs/product/client-project-v1.md#offline-exact-response-export)
for identity, privacy, input bounds and file-safety requirements.
`--python-client requests` or `--python-client httpx` selects a
[Python-only project](../docs/product/python-client-project-v1.md); its explicitly
versioned timeouts are per-operation, not the Go/JavaScript overall deadline.

`python3 tools/update-backend-ip-ranges.py` regenerates
`apps/origin-trace-backend/assets/backend-ip-ranges.json`, the provider ranges
the [backend map](../docs/product/backend-map-v1.md) attributes remote addresses
with. It downloads the Cloudflare, Fastly, AWS and Google lists, so run it only
as maintenance and review the diff; `--input-dir` reads saved copies instead.
The map itself never touches the network. `node tools/check-backend-map-ui.mjs`
drives the Backend screen offline. `node tools/check-flow-workspace-ui.mjs`
drives the Flow workspace the same way: what its trail keeps, that every pane
counts one selection alike, that the timeline shows the chosen request's
renderer, and that a CFG opened by a pick is not kept for the next session.
`node tools/check-jwt-verdict-ui.mjs` edits each JWT field after a verified
token and expects the verdict to be gone.
`node tools/check-count-text.mjs` tests the count words and refuses a count in
any UI script that is written with a fixed plural.

`python3 tools/reload-button-texts.py --source <src>` takes the texts of the
browser's reload and stop button from Chromium in every language, by which
Origin Trace tells whether a tab loads.

`python3 tools/update-chromium-names.py --write --source <src>` takes the names
of the Chromium enum values the browser records by number (cookie exclusion and
warning reasons, net errors, resource types, referrer policies, CSP directives)
from the pinned Chromium tree into
`apps/research-ui/evidence_models_chromium.js`, the one copy the page loads and
the backend compiles in. `--download` reads the pinned files from GitHub
instead. `--check` is part of `make lint` and fails once the pin moves, and
`make brave-probe-check` compares the names with the tree it compiles.

Run `python3 tools/validate-evidence-store.py path/to/events.jsonl` to validate
normalized protocol v2 or v3 evidence, including runtime fingerprint operations
and artifact capture success or failure records. Validation checks record shape,
inline payload bounds, and sensitive HTTP metadata; it does not prove capture
completeness. Its record rules live in `evidence_store_validation/`, one module
a protocol area. Keep the category and event-type allowlists in
`evidence_store_validation/schema.py` aligned with
[`include/reb/event.hpp`](../include/reb/event.hpp).

The CDP candidate bridge, live browser debugger, and associated browser-control
harnesses have been removed. `node tools/check-origin-trace-debugger.mjs
--field-provenance-only` checks retained offline models and native evidence UI
contracts. Its cases live in `origin-trace-debugger-check/` as contiguous
groups of cases, run in the order the entry point imports them; `harness.mjs`
holds the command line and shared fixtures. Former rendered-browser flags fail
explicitly; this is not rendered acceptance. The C++/Rust/JavaScript native observation gate is part of `make check`.

Use `node tools/export-captured-har.mjs --input request.json --output request.har` for bounded offline [HAR 1.2 export](../docs/product/har-export-v1.md). New source timing is required; unknown required phases are refused, never filled with zeros.
Use `node tools/export-graphql-sdl.mjs --input introspection.json --output schema.graphql` for [offline GraphQL introspection to SDL](../docs/product/graphql-sdl-v1.md). It reads saved schema JSON only and never queries a target.

Use `node tools/vm-semantics.mjs --help` for offline VM trace inspection, observed paths, paged location occurrences, exact-step retrieval and declarative opcode hypothesis validation. The [v1 contract](../protocol/vm-semantics-v1.md) distinguishes supplied state observations, inferred candidates and unknown semantics. Explicit output paths use private no-overwrite publication. The same models back the existing VM view.

Use `node tools/vm-agent.mjs --help` for the optional [bounded VM agent facade](../docs/development/vm-agent.md): offline JSON capabilities and supplied-trace analyses, strict exact-run reads, and explicit scoped controls for existing owned native fixtures. Imported traces remain inert; the facade never creates sessions or retries uncertain commands.

Use `node tools/vm-agent.mjs opcode-ledger --definition VM.json --input LEDGER.json`
for the [offline opcode evidence ledger](../protocol/vm-opcode-ledger-v1.md), including
strict import validation, exportable entries and explicitly bounded definition-table
coverage. Source references and test statuses remain unverified researcher assertions.
Use `node tools/vm-agent.mjs create-opcode-ledger --definition VM.json` for an
empty hash-bound ledger on stdout, or
`node tools/vm-semantics.mjs create-ledger VM.json NEW-LEDGER.json` for a private,
no-overwrite local file. Both create the existing reimportable ledger contract.

The CDP Traffic, debugger and browser capture comparison workflows were removed
with their make targets. Native event transport tests and offline UI model tests
remain in the normal gates; `make webkit-layout-check` checks layout in an offscreen
WebKit view and `make rendered-ui-check` drives the packaged app. Full live-browser acceptance requires a rebuilt
instrumented Brave and is not established by these offline checks.

## Live acceptance

`check-live-acceptance.py` runs the paired-release
[live acceptance](../docs/development/paired-release.md#7-live-acceptance)
through a Brave built from this tree. It serves the owned fixtures in
`live_acceptance/` on 127.0.0.1, plus `localhost` at the same port as a second
site, and starts one visibly labeled `--localhost-only` session per row, or
more where the row says so, each with `--fresh-profile` so no browser state carries from one kind to the next, and
without [filter lists](../docs/development/brave-filter-lists.md), whatever the Mac
holds:

| Session | Start | Areas |
| --- | --- | --- |
| `content` | The runbook's content flags, with `--promise-stacks` | baseline, #425 tabs, #427 headers, #428 bodies, #429 stacks, #430 cookies, #434 phase 1 debugger, #436 limits, Wasm sampling windows and reset |
| `records` | The content flags | Records that builds through v0.6.0 lost or left unnamed: 15 POSTs that leave no hole in the session's numbers (#622); Wasm memory that grows in its first task, a transferred buffer, repeated contents and a `sourceURL` label (#622, #626); an endless Wasm task whose records arrive while it runs and outlive its process (#626); a module backlog named once a window (#572); invalid Wasm bytes, `WebAssembly.validate` and a module loaded twice (#633) |
| `exchanges` | The content flags | Exchanges the capture left out or told wrongly, beside what the server saw: CORS preflights; what a service worker answered; who asked for each load the browser starts later; `data:` URLs, answers Opaque Response Blocking kept from the page, and requests the page's policy or the browser refused; and a shared worker's lost headers |
| `volume` | The content flags | #428 and #436: over 256 MiB of request and 512 MiB of response bodies, each over 64 MiB, a 24 MiB script and 5,000 POSTs kept whole, while the browser process's footprint is measured against the same page in the same Brave without a session |
| `wasm-every` | The content flags, with `--wasm-every-record` | The Wasm sampling loop with every record kept: one full `br_table` and `call_indirect` record per call, one unbroken ordinal, no sampling gap or overflow identity, and a `NOTE` with the page's calls per second, the store's records per second, the drain after the loop and the browser's footprint |
| `tables` | The content flags, with `--js-invocation-sites` naming 300 functions of one served script and `--guest-adapter` naming the QuickJS fixture recipe with a sample limit of 65536 (needs `npm ci --ignore-scripts --prefix tools/quickjs-native-fixture`) | The limits of 64 and 256 that refused or dropped: every call of all 300 tracked functions in its own u32 slot with ordinals 0 to 2 and no invocation gap; 600 Console resource completions read in `more` pages with none dropped; 300 child documents whose first, 41st and last keep their document ID when they report again; over 256 QuickJS guest samples and 300 host records, each parented by a retained dispatch, with no sampling or host-parent gap |
| `reserve` | The content flags, with `REB_ARTIFACT_DISK_RESERVE_MIB` 1 TiB above the free space | #436: every body is refused for the disk reserve and named so in its record, row and the session summary |
| `metadata` | Without `--request-content`, `--confirm-sensitive-capture` and `--canvas-images` | No header, cookie or body value is recorded; an `eval` frame reports `source_not_retained` |
| `no-stacks` | `--request-stacks=false` in place of `--request-stacks` | No stack walk runs |
| `ends` | Seven short content sessions, each ended another way | #629, #694: Brave quit, Ctrl-C in the launcher's terminal, Brave stopped by SIGTERM, a time limit that passes while Brave stays open, a closed tab (needs Accessibility), a page left for another site, and a killed page process. Every stream's end record with the reason that fits and nothing dropped, the browser's queue delivered, all nine cookie reads of the page counted or, for the killed one, a gap that names the lost count, and a session verdict without an unproven end |
| `workers` | Two sessions, the second with `--js-dispatch-sites` for the interpreters the first one stored | #674: dedicated workers from every kind of source, two workers of one script, a terminated one, a shared and a service worker and two worklets each write their own dispatch records |
| `accounts` | Wasm sampling with a time limit the session reaches | #672: kept, identity and omitted counts add up to the steps the page made; #660: the broker's stop record counts named gaps apart from queue drops |
| `recorded` | `--complete-recording`, ended by quitting Brave | Two tabs with a worker, a Wasm module and a request each: every stream whole, the functions that ran and the step of the request read back |
| `sockets` | Two sessions: a content one that reaches its time limit, and one without content | [WebSockets](../protocol/native-websocket-v1.md) on a server of our own, from a page, a dedicated, a shared and a service worker, and as a `WebSocketStream`: text, binary, an empty message, 3 MiB, 2,000 small ones, with and without compression; refused, never answered, closed by either side, dropped, gone with its frame, refused by the page's policy, closed by the page too late and with messages unread, and still open at the limit. Every message in order with its size on the wire where the browser saw it, who ended each and how, and the handshake's headers |
| `pausing` | `--native-debugger` | #434: a conditional breakpoint with its scopes, step and resume, and a requested pause with either a page or its busy iframe selected, named as requested. Then a page for each fault an older browser had: six ways to leave a stopped page, text that is no Unicode, large objects, values that are not available, private fields and entries, conditions that cannot work, a page that cannot answer, and the Console during navigations and with commands that wait for a busy page |

It drives each page with `session_action` `open_url` (a trusted click opens the
#425 popup), compares the stored evidence with the requests the fixture server
received and the responses it sent, and ends each session with `end`. Each case
prints `PASS`, `FAIL`, `SKIP` with its reason, or `MANUAL` with the exact steps
when it needs a person, DevTools, a profiler or HTTPS. A `SKIP` (the machine
could not set the case up, such as no brotli encoder or fewer than 30 service
worker clients) or `MANUAL` case never passes, and the final `RESULT` line
counts both. The command exits 1 on any `FAIL` and 2, after
`UNAVAILABLE: ...`, when no browser is given.

```sh
REB_BRAVE_BINARY="/path/to/Brave Browser Development" make live-acceptance-check
REB_BRAVE_BINARY="..." LIVE_ACCEPTANCE_SESSION=content make live-acceptance-check
python3 tools/check-live-acceptance.py --brave "..." --session content --only stacks,headers \
  --sessions-root /absolute/kept-evidence
python3 tools/check-live-acceptance.py --serve --port 8765   # fixture pages for the MANUAL steps
```

Without `--sessions-root` each session's evidence is removed after the run. The
Python brotli module or a `brotli` executable enables the brotli case.
`check-live-acceptance-test.py`, part of `make lint`, needs no browser: it
requests every fixture route, syntax-checks the page scripts and compares the
expected stack frames with the frames V8 records (with Node.js), and runs each
check against a stand-in backend with the real API's JSON shapes, on matching
and on differing evidence. Its test cases live in `live_acceptance_tests/`.

## Many agents, and one virtual machine

`vmre.py VERB --endpoint-file FILE` takes a virtual machine in a captured page
apart, in JavaScript or Wasm: which code interprets, what each handler is, and
the guest program. `open-session.py SESSION_FOLDER` opens a finished session for it
and for every other reader. It works over `reb-api mcp`, at the permission level you give:
[vmre](vmre_kit/README.md). `agent-swarm.py` puts many agents on one owned
session, as a load test and as a scripted run of the
[swarm playbook](../docs/development/agent-swarm-playbook.md):
[agent swarm](agent_swarm/README.md). `make agent-swarm-check` tests both.

## How well do agents take a virtual machine apart

`vm-benchmark.py` serves small programs of ours inside virtual machines that
other projects wrote, makes a stored session of each, and scores what a solver
says about it: [VM benchmark](vm_benchmark/README.md). `make vm-benchmark-check`
tests the scorer and the corpus.

## Twin runs

`twin-runs.py LOW HIGH --control LOW2` compares two stored sessions of one page
and says whether they differ in ways capture should not cause.
`check-twin-runs.py` measures, with an owned page and a real Brave, what each
capture configuration costs a page that times itself. `measure-dom-cost.py` times
single calls from a page into the browser among 100, 2,000 and 40,000 elements, and
larger work, and compares two builds of the browser. See
[twin runs](twin_runs/README.md).

## The first real recording

`first-real-recording.py` records owned pages completely and, given a
`reb-replay`, replays them, then prints what held for each. `--keep` keeps the session
folders of the cases that passed too. See the
[live check](../docs/development/complete-recording-live-check.md#start-with-one-command).

## Values of a replay

`replay-recording.py --values RECIPE` writes what stands at the places of a recipe to
`values.jsonl` beside the replay. `replay_values.py REPLAY_FOLDER` prints the same lines
for a replay that is there already, from its `states.bin`. See
[the replay tool](../docs/product/replay-tool-v1.md#values).

## The replay program of a release

`package-replay-program.py` packs `reb-replay` of a browser build, V8's data, the dumps of
that browser's globals and the license notices into `reb-replay-vX.Y.Z-macos-arm64.zip`,
after the packed program matched a recording of that browser. `replay_package.py` holds
what such a ZIP and its folder have to be: `check` and `unpack`. The scripts of a release
use it too, and `replay-package-test.py` tests all of it with synthetic files. See
[the replay program](../docs/development/paired-release.md#the-replay-program).

## Shape of a page's global

`tools/global-shape/collect.mjs` opens an owned loopback page in a browser with a new
profile and writes what `walk.js` finds there: the names, kinds and order of
everything on the page's global, with digests in place of values. `compare.mjs` names
each difference between two dumps. With `--page full` it also leaves one dump for each
kind of worker: dedicated, shared, service, and an audio worklet. The last two need a
secure page, so not with `--insecure`. `browser.json` has the CDHash of the browser's app,
so that dumps are not taken for those of another build. The result and its use are in
[reading values from a replay](../docs/product/value-replay-v1.md#the-pages-global).

## Integrated browser inputs

`brave_patch_contract.py` validates patch destinations against their independent
Git checkout owners, finds each ordered stack's applied prefix in a private
index, copies the overlay files whose bytes differ, and holds the per-workspace
source lock that sync, bootstrap, the integrated build and `advance-patch` share.
`check-integrated-brave-state.py` preserves pinned source receipts and the
build intents (`begin`) that let an interrupted init, sync or preparation
resume; its explicit `adopt` mode accepts only verified tooling or
byte-equivalent patch-routing handoffs, without changing the previous receipt.
The bounded Git fixtures in `check-integrated-brave-state-test.py`, grouped by
command in `integrated_brave_state_tests/`, exercise replay, added files,
ownership, interrupted phases, out-of-order stacks, the lock, receipt
preservation and rejected production/upstream changes. See the
[integrated build guide](../docs/development/integrated-brave-build.md) for the
complete command and remaining runtime gates.

The integrated input guard also provides `advance-patch` for a one-file native
patch compatibility fix. It validates the prior receipt, clean source ancestry,
unchanged pins/overlays/patch inventory and ordered replay before changing the
verified destination. Private before/after backups and an audit permit checked
recovery; unknown edits and conflicting receipts are preserved. See
[the integrated build guide](../docs/development/integrated-brave-build.md).

Its `carry` mode copies a finished, recorded workspace and prepares the copy for
a newer commit with the same pins. `brave_carry.py` holds the parts: which source
changes a copy can follow, the clone, the new folder name in Siso's records, the
disk measure, and `run`, which watches the disk during a build step of a carried
checkout and refuses one that read the previous workspace. See
[carrying a finished build forward](../docs/development/integrated-brave-build.md#carrying-a-finished-build-forward).

## Long-session evidence fixture

`long-session-fixture.py OUT` writes a deterministic stored session from authored
data only: an early Wasm module, the runtime read that starts an early request and
that request's renderer and browser records joined by Origin Trace edges, then
200,000 newer requests, runtime reads and 300,000 JavaScript artifacts (about
450 MB of events; `--requests` and `--artifacts` change the counts). A reader that
keeps only a newest window, a first page or a fixed number of rows loses the early
records, so serve it with `origin-trace-backend --store OUT/events.jsonl
--trace-store OUT/origin-trace.jsonl --artifacts OUT/artifacts` and check that
reb-api, MCP and the app reach them.

## Native broker allocation benchmarks

`benchmark-event-json.cpp` compares the allocating compatibility API with the
caller-owned serialization buffer, including allocation counts, output-size
checksums, and alternating run order. Build it with the same compiler and flags
as the native broker:

```sh
c++ -std=c++20 -O2 -Iinclude tools/benchmark-event-json.cpp src/capture/event.cpp \
  -o /tmp/reb-event-json-benchmark
/tmp/reb-event-json-benchmark 2000000
```

Compare two real broker executables with:

```sh
python3 tools/benchmark-event-broker.py \
  --baseline /path/to/old/reb-event-broker \
  --candidate /path/to/new/reb-event-broker
```

The tool uses the same generated, bounded 200,000-record fixture. It alternates run order after
one warmup per executable, verifies exact SHA-256 equality of every evidence
store and all broker/index statistics, and reports both wall time and child
CPU time. Each fixture group has four Canvas records followed by one renderer
request and three exactly linked browser lifecycle records. Stream sequences
remain contiguous. The default enables both sidecars; `--without-sidecars`
measures the event store alone. `--transport socket` exercises authenticated
local IPC and per-batch live flushes when the host permits Unix sockets.
Temporary synthetic evidence is removed at exit.

Build both revisions with the same compiler and flags on the same host. Keep
competing builds stopped when comparing elapsed time; cloud-host scheduling and
filesystem contention can dominate this small allocation change. These are
component and real-broker measurements, not rebuilt-Brave performance or capture
completeness evidence.
