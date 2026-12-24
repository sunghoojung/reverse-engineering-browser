# Origin Trace backend

Rust provides local evidence analysis, HTTP API and CLI/MCP adapters. Capture is
native Brave/V8 C++. CDP execution and its transport, injected hooks, evaluation,
stepping, live heap inspection, page screenshots, replay and browser automation
have been removed; there is no fallback or replacement claimed for those features.

`/api/debugger` and its subroutes return HTTP410 and are absent from OpenAPI/MCP
discovery. The old `--debugger-transport` and `--devtools-active-port` options are
rejected. The CDP-backed `/api/network/catalog` and `/api/network/request` reads
were also removed and return 404; native network records keep no bodies to
rebuild them. Session context and deobfuscation keep their version 1 debugger
fields as fixed retirement values. The OpenAPI document carries no schema for a
removed route: a backend test fails if any component schema is unreachable or
any `x-source` path is missing.
Native Console and the explicitly owned VM fixture debugger remain separate,
native-backed features. `/api/vm-debugger` is not the removed CDP debugger.

## Development

Use the repository Makefile and `.agents/skills/reb-validation`:

```sh
make origin-trace-backend
cargo test --locked --manifest-path apps/origin-trace-backend/Cargo.toml
make lint
make check
make e2e
make sanitize
```

The backend binds loopback only and verifies request origin/host. Capture session
and artifact identities are explicit; missing evidence does not become inferred
causality. Existing artifacts, VM analysis, native events, source facts, bounded
decoding, saved collections and evidence export remain local workflows.
Only `reb-api mcp` exposes the existing versioned HTTP contract; effectful tools
remain opt-in, not authorization to inspect an unowned target.

## VM analysis

[`src/vm/service.rs`](src/vm/service.rs) runs the analysis on one worker thread,
one run for one state of the stores, outside the readers other requests share.
Callers join a run, and it is published for the next call when they left. A run
([`src/vm_store.rs`](src/vm_store.rs)) streams the event store, folds each record
into what the documents need of it (`Facts`, `Runtime`, the request links) and
lets it go, so memory follows the distinct sites, functions, opcodes, requests
and sampled guest dispatches and not the length of the session. The next run
goes on from where the last one stopped and must answer as one that reads the
store from its start; `src/vm/continuation_tests.rs` holds it to that after
every line and inside each. A line that is no record, or too long to be one,
is skipped, counted and named by its line in `input_coverage.omissions`. The
waits and the answer before a run ends are in
[`protocol/http-api.md`](../../protocol/http-api.md#vm-analysis-runs).

During a live session the launcher keeps the stored documents current with one
`origin-trace-vm --follow` ([`src/vm/follow.rs`](src/vm/follow.rs)). It analyzes
again each time the manifest or the capture provenance changed, and goes on in
the same way, so a content is read and analyzed once however often the manifest
grows. Events alone start no analysis, so the stored documents can lack the last
samples while the session runs. The cleanup stops it with `SIGTERM` after the
browser, the broker and the receiver, and it then analyzes what came since its
last look: 0.05 s for a small session, and with an unoptimized build 0.2 s
beside 100,000 events it had read before and 3.6 s for 100,000 new ones. After 5
seconds it is killed, the launcher's log says `forcing owned child`, and the
documents can stay as they were. A later analysis of the ended session, such as
`get_vm_opcode_workspace`, reads the store itself and has everything.

## Locks and reader slots

Reads of the stores and artifacts run on blocking threads, four at a time: each
holds a reader slot (`App::blocking`) until it is done. There is one order for
everything a read can wait for: an async lock, then a reader slot, then the
request index or a std lock. Whoever holds the request index or a std lock must
never wait for a slot. With both orders in use, four reads that hold every slot
and wait for the index, and one that holds the index and waits for a slot, stop
the backend for good.

- `src/request_index/shared.rs` keeps the lock of the request index private.
  `with` runs a closure on it from a thread that may hold a slot; `run` runs one
  without taking a slot. Neither closure can wait for a slot, because that takes
  an `.await`.
- [`clippy.toml`](clippy.toml) refuses `blocking_lock` on every other async
  lock, and `block_on`, so `make lint` fails on the calls that would bring the
  other order back.
- `tests/http/concurrent_reads.rs` reads with more clients than there are slots
  and fails when one gets no answer.
- `src/app/api_calls.rs` lists the unanswered calls for `/api/health`, which
  takes no slot and no lock that is held during a read.
- A client can stop reading an answer and stay connected, so no answer holds
  what others wait for while its body is sent. `src/app/streamed.rs` has the two
  ways to send one too large for memory: `Spool` writes it to a temporary file
  under the slot and sends it after, and `placed` writes it while the client
  reads and gives its export place up when the client stops.

## Graph layout

`POST /api/graph-layout` lays out graphs the UI sends with Triskel, vendored
unmodified with its {fmt} headers under [`vendor/`](vendor/README.md).
[`build.rs`](build.rs) compiles them, one Triskel file from a copy with an
upstream defect fixed ([Fixed at build time](vendor/README.md#fixed-at-build-time)),
with the C ABI bridge in
[`cpp/triskel_bridge.cpp`](cpp/triskel_bridge.cpp) as C++23 at `-O2` in every
profile, so the backend build needs GCC 14 or later, Clang 18 or later, or a
current Apple Clang; CI sets `CXX_x86_64_unknown_linux_gnu=g++-14` on Ubuntu
and `CXX_aarch64_apple_darwin=clang++` on macOS, which also keeps the cc crate
off CI's sccache compiler shim.
Only the hidden `--graph-layout-worker` mode of this binary calls Triskel, in a
contained process per request with a memory limit; the server never does. A
request has no size limit or deadline and a graph no time budget, and a client
that goes away stops its worker. Measured costs and failure statuses are in
[`protocol/http-api.md`](../../protocol/http-api.md#graph-layout). The packaged
app ships the MPL-2.0 and MIT texts, with where Triskel's source is, as
`Contents/Resources/GraphLayoutLicenses.txt`.

## Live capture lifecycle

A live backend (`--socket`) belongs to one native event broker, which the
launcher starts first. The backend reads the broker as running while some
process holds the exclusive lock the broker keeps on its event store guard
(`<store>.reb-lock-v1`) for its whole life. The kernel drops that lock even
when the broker is killed, so a socket file left behind never reads as a
broker. Every capture surface reports one `capture_state`: `running`,
`stop_requested`, `stopped`, `ended` (the broker shut down on its own and
removed its socket), `lost` (it is gone and left its socket, so it was killed
or crashed), or `not_live` for idle and demo backends. Exits are final.

Stop signals only a running broker, and only while `--broker-pid` still names
the process it named when the backend started; the start time is compared, so
a reused PID is never signaled. A stop that times out stays `stop_requested`
and can be repeated. Clear refuses while the broker runs and empties the
derived trace and signal stores before the event store, so an interrupted
clear never leaves derived records for cleared events; clearing again finishes
it. A complete recording's launcher also passes `--recording-directory`
(`session/recording`, only with `--session-complete-recording`): clear removes
that folder first, with the same checks as the stores (this user's, private, no
links) and reports `recording_removed`, and it refuses, removing nothing, while
the recorder holds the folder's `recorder.lock`. The reader's index beside the
recording (`recording-index/`) and the replays of it (`recording-replays/`),
which hold what the recording held, are removed
right after the recording and before any other step, so no later failure leaves
them behind; a clear that cannot remove one says so and finishes when repeated.
`--demo-evidence` with `--socket`, and `--broker-pid` without `--socket`,
are rejected at startup.

Endpoint files keep their one-line format. The backend holds an exclusive lock
on the exact file it published until it exits, and publishers serialize on the
directory, so retiring removes only that file, never a successor's at the same
port. `reb-api mcp` refuses an endpoint file that no running backend holds as
stale, which is what a killed backend leaves behind. `--owner-pid` stops the
backend, retiring its endpoint, once that parent process is gone; the app's
private stored-evidence backend uses it.

## MCP agent workflow

`reb-api mcp` answers `initialize` with a short workflow guide (orient,
evidence filters, the Console in a chosen frame, document-start for child
frames, invocation sites and, with `--allow-session-start`, starting and
ending a session), written in `src/bin/reb_api/mcp/guide.rs`. A unit test in
`src/bin/reb_api/mcp/tests/guide.rs` fails if the guide names a tool the
contract does not serve. Tool descriptions come from the
OpenAPI operation descriptions in `protocol/openapi.json`.

- `src/session_launch.rs` turns `start_live_session` options
  (`src/session_launch/options.rs`) into launcher switches. Request content
  and its byte budget, request stacks, document-start permission, invocation
  sites and digests are set only from named options; inherited switches are
  removed or forced off. Saved sites come from the agent sessions' own store
  and are armed from a private per-launch copy
  (`src/session_launch/session_files.rs`).
- `src/native_console/frames.rs` annotates every target with `frame`, and
  child frames with `top_relation` and `out_of_process`, derived from the
  listing, and `src/native_console/session.rs` reports a live connection's
  `selection` (`selected`, `stale`, `none`).
- `src/session_context.rs` reports `capture_options` from the launcher's
  `--session-*` labels.

`tests/mcp_stdio/agent_sessions.rs` and `session_options.rs` drive agent
sessions through a stand-in launcher, and `make native-console-check` drives
the iframe Console flow through `reb-api mcp` against the real C++ bridge and
a synthetic browser peer. The
recipes are in the [agent cookbook](../../docs/development/agent-cookbook.md)
and the [`reb-api-workflow` skill](../../.agents/skills/reb-api-workflow/SKILL.md).

## Recording streams

`src/recording_stream/` reads `recording/` of a session
([contract](../../protocol/native-recording-stream-v1.md)): the container
(`source`, chunks of 2,097,152 words with bounded memory), the cursor and
registry (`cursor`, `registry`), the walker that runs the stored Wasm and
JavaScript against the stream (`walk*`, with `wasm_map` and `js_code` decoding
the stored code), the outside input records (`inputs`; a record of more than 255 words is
read one piece at a time, `inputs/tail.rs` keeping what the next `host_more` must hold, so a crossing of any size costs
one piece of memory), the index
(`index`, `build`: SQLite checkpoints of the frame stack beside the stream in
`recording-index/`), the verifier (`verify`) and the queries (`query`,
`service`). `src/app/recording.rs` serves them; see
[Recording streams](../../protocol/http-api.md). One worker (`follow`) indexes
the open streams. It works on a stream that was just opened, that a request asks
for or that the recorder's manifest says something new of, and looks at no other,
so an idle backend costs one look at the manifest however many stream folders
there are. The stream stays the only
authority: an index that is missing, damaged, from another version or built from
other words (its source's name, first words, words before the last checkpoint,
every closed chunk's digest, length) is rebuilt, and a stream is never changed.
A `js_script` record has five words and the reader refuses any other count, as
the contract says; a record of four, which a recorder wrote before the origin
word existed, is refused too and is not read as a script with no origin. The
queries give the origin raw (`line_offset`, `column_offset`) beside where the
text is stored. They give no file, line or column of a position and do not scan
the text for a `sourceURL` comment, so nothing here shows a place as V8 does.
The definition tables of the registry are bounded in bytes (`registry.rs`), and
the index of a definition-heavy stream weighs about as much as the stream, 1.03
times at the default checkpoint cadence (`tests/definitions.rs` measures both). Tests carry their own stream writer and
executors for Wasm and JavaScript (`src/recording_stream/tests/`) and share no
code with the reader. `tests/vectors/` holds the golden streams of the Wasm flow
lane and of an independent review generator with the steps each ran;
`tests/dump.rs` opens a bare `<name>.words` file with its `<name>.module<i>.wasm`
files (what `REB_WASM_FLOW_DUMP_DIR` receives) through the same reader, and with
that variable set to a folder the V8 cctests wrote, checks every stream in it
and reports every stream that is not whole, not only the first. It pairs the
files with the stream's modules by SHA-256, because the stream names modules in
the order they first ran and the files stand in the order the scenario made them:
every named module must have its file, and a file the stream does not name must
be a module that never ran.
`tests/js_folder.rs` does the same for what `REB_JS_STREAM_DIR` receives
(`<case>/streams/1/<n>.rebr`, `marks.txt`, `scripts/<id>.js`, no manifest): it
reads each stream to its `stream_end`, compares the text of every script with
V8's own file, and replays the stream's decisions to compare the `mark(n)`
calls it reaches, in order, with `marks.txt`, failing on any difference. Run it
after the cctests with nothing but the folder and a cargo build:

```sh
# Both kinds, as the Native V8 workflow's `read-v8-recordings` jobs run it on
# what V8 wrote for x64 and for arm64: <folder>/javascript and <folder>/wasm.
tools/read-v8-recordings.sh /path/to/folder
# The same for a V8 that runs its code in a simulator, as the arm64 one does there.
tools/read-v8-recordings.sh --simulated /path/to/folder
# JavaScript only.
REB_JS_STREAM_DIR=/path/to/dump cargo test --locked --lib \
  --manifest-path apps/origin-trace-backend/Cargo.toml \
  recording_stream::tests::js_folder -- --nocapture
```

It prints one line for each case; with the variable unset it does nothing, and
set to a folder with no case it fails. A script V8 had already dropped has no
file and is counted, not compared. V8's files are UTF-8 with each lone
surrogate replaced, which a script marked as holding one is allowed; every other
byte must match.

## Guest VM states

`src/vm_state/` reads the `states.bin` of a replay
([contract](../../protocol/vm-states-v1.md)) and answers about it
([design](../../docs/product/vm-states-v1.md)):

- `machine` makes an index in one pass over the file: the changes of each cell, in
  order, so that what a cell held at a step is one search. `column` keeps a long run
  in a file without a name that is mapped, so a run does not have to fit into memory.
- `finder` (JavaScript) and `finder_wasm` say which value has which role, `meaning`
  which rule gives what an instruction stored, and `silent` which instructions wrote
  a value that was there already. `model` puts them together.
- `view`, `listing`, `trace` and `picture` make the answers.

`src/vm_replay/` runs the job: it reads the dispatchers of a recording, writes a
recipe, starts `tools/replay-recording.py` in a process group of its own, and keeps
the four machines read last. Only `POST /api/recording/states/actions` starts it.

Which runs of an instruction are looked at is drawn at uneven distances
(`spread.rs`). Every n-th is wrong here: a guest VM runs in loops, and every n-th run
can be the same place of the loop.

`tests/support/vm_states.rs` has guests that run in the test and write what they
hold, so each answer is checked against what the guest itself says. For timing,
`cargo test --release --lib vm_state::tests::a_long_run -- --ignored --nocapture`
reads a run of `STEPS` steps.

## Native Wasm observations

See [native-wasm-dispatch-v1](../../protocol/native-wasm-dispatch-v1.md). Runtime
sampling stays C++; Rust validates exact artifacts and physical dispatch sites,
and the viewer displays native observations without calling them guest PCs.
`get_events` also returns `wasm_observation` decoded from the event payload
alone, including for a module that has no opcode workspace.
Physical observations and adapter guest samples can describe the same br_table
execution, so workspaces count them separately and never add them.
A rebuilt browser is required. Portable tests are not a full native browser build.

## Limits

Removed CDP functionality is unavailable rather than silently routed through a
fallback. Native artifact/source coverage can be narrower than previous CDP
capture. Workers, arbitrary interpreter guest PCs and host causality require
additional native implementation and verification. Saved legacy CDP metadata
retains its historical provenance; a current native session never relabels it.

## Dispatch classification and opcode claims

Classification and workspace extraction share one per-artifact work and memory
budget. The parsed semantic gate only removes recovered opcode claims and reports their
count; it never changes the detector tier, score, finding ID or dispatch
inventory. See the [classification contract](../../protocol/vm-dispatch-classification-v1.md).
Claims come from switches and handler tables, including function arrays,
rotated loops, aliases and called temporaries, helper fetches, and threaded
chains and cycles whose next-handler index is fetched at an advancing
cursor. Their short owned test programs, each beside look-alikes that must
claim nothing, are inline in `src/vm_review_inputs.rs`.
The scaling test exercises analysis plus workspace extraction, and the ignored
`vm_opcode::tests::measure_classifier_pipeline` test accepts a newline-separated
input list through `REB_CLASSIFIER_MEASURE_INPUTS` for local measurements.

JavaScript classification uses unmodified Oxc 0.155.0. The successful parse is
shared by classification and binding proof. A linear AST prepass admits the
upstream semantic ancestor walks and block-hoisting expansion before they run.
Every classification caller re-executes itself through a shared hidden worker
entry, including the CLI, backend, API executable and Cargo harnesses. Packaged
names do not change worker selection; no sibling analyzer is discovered.
The standalone `OriginTraceVMAnalyzer` is the batch CLI and the one that follows
a live session.
Artifacts of any size are analyzed in full within a separate temporary heap
ceiling: the machine's physical memory less a reserve. The worker allocator
checks every allocation before calling the system allocator, including arena,
semantic, indexing and serialization storage. Refusal exits only that worker,
with fixed-size allocation/work telemetry. The caller keeps the same artifact
work ledger, which counts work without a budget. A five-minute deadline
plus one minute per started MiB is only a hang backstop. Worker timeout, crash,
spawn and protocol failures are distinct counted `analysis-worker-failed`
omissions, never saved or cached. The CLI fails and the API returns 503; an
unchanged-input retry runs again. Workers clear inherited environment variables,
close extra descriptors and deny network access. Source crosses anonymous pipes only;
it is never executed or written to a temporary source file.

Reserved 32/64 MiB recursive stacks are separate from heap accounting. Actual
worker allocation peaks (including 32 bytes of overhead per allocation) are
reported by the ignored measurement test as `parser_peak_bytes`. Process RSS
also includes resident stack pages, allocator/runtime overhead and the parent;
measure both processes together. An 18 MB bundle classifies in about 2 s at
330 MB peak RSS on a local workstation, not a guarantee about unrelated
concurrent work. Excessively nested and unavailable-worker inputs have counted
omissions.

Claims describe the statically bound table. Runtime replacement through `eval`
or `Function`, Proxy or reflection, global-object writes, sloppy `arguments`
aliasing, and conditional or never-executed initialization are not modeled.
Runtime evidence from native guest capture is the authority for what actually
executes.
