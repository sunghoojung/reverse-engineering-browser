# Native response artifact linkage component pipeline

Run the component and production-service checks:

```sh
python3 tools/check-native-artifact-capture.py \
  --receiver build/reb-artifact-receiver \
  --broker build/reb-event-broker
```

Add `--analyzer /path/to/origin-trace-vm --backend /path/to/origin-trace-backend`
for the real analyzer and loopback HTTP/UI-controller path. The configured
`make native-artifact-capture-check` runs these stages. `--output NEW_DIRECTORY`
retains an inspectable corpus and refuses an existing directory. With no optional
binaries, the native sinks and in-process production receiver are still compiled
and executed; omitted stages are explicitly reported as skipped.
`REB_PROBE_TEST_SANITIZERS=address,undefined` enables instrumented component builds.
The stages live in `tools/native_artifact_capture_check/`: `drivers.py` compiles
the C++ drivers, `services.py` drives the receiver and broker executables, and
`stores.py` checks what they stored.

## What actually executes

- The unchanged production `native_network_capture_sink.cc` assigns request and
  response sequences. The unchanged `native_artifact_capture_sink.cc` admits the
  source body, carries its exact response creator, processes completions, and
  emits the capture result.
- Production `ArtifactReceiver::ReceiveOne` consumes the actual native artifact
  wire bytes, validates them, computes the content hash, and persists source and
  metadata. ACK status and artifact ID come from its return value and
  `LastArtifactId`, not a canned success callback. Its ACK is serialized through
  the matching production/native wire structures before delivery to the sink.
- Optional production artifact-receiver and event-broker executables read those
  unchanged bytes over their supported stdin boundary. The receiver runs with
  `--allow-sensitive`, as a request-content session does, because the corpus
  carries `request_body` artifacts. Metadata and immutable
  bytes are compared with the in-process receiver's store. Corpus wire hashes
  must remain unchanged after every downstream stage.
- Optional `origin-trace-vm` analyzes the retained repository-authored
  `tools/fixtures/vm-workspace-effects/stack.js` and initialized runtime bytes.
  Candidate results and their exact request links are asserted. No interpreter
  source, guest program, or captured code is executed to make a finding.
- Optional `tools/check-vm-request-linkage-ui.mjs --pipeline` starts the real
  backend, loads its HTTP evidence, and invokes the production Traffic/VM
  controller. The pipeline runner supplies `REB_VM_LINKAGE_PIPELINE` (manifest)
  and `REB_VM_LINKAGE_BACKEND` (binary). The shared opcode cache remains
  session-wide; the selected workspace resolver must match the exact artifact,
  content hash, and finding, and resolve no workspace for an unlinked request.

- The production `native_probe_host.cc` guest boundary is compiled against
  narrow content/Mojo/shared-memory adapters and driven into the production sink:
  every refusal becomes a gap in the refused record's own sequence slot, module
  verdicts reach the renderer client, host records keep exact parents, and
  `Disable` publishes records the renderer already queued.
- The same host closes a renderer's queue when its stream ends: the records
  published behind a slot whose writer died are recovered, each slot claimed and
  never published is counted, drops are reported when the last pass popped
  nothing, and one `capture_stream_end` record carries the numbers the renderer
  took from its queue's shared sequence word and what became of each one: the
  figures close `issued = stored + drops + refused + unpublished` exactly after
  a producer is killed at each step of taking a number, writing and publishing,
  and a lying word can only make a stream read incomplete. The record is checked
  against the core's `IsValidCaptureStreamEnd` and reproduces every valid byte
  vector of `protocol/capture-stream-end-v1.vectors.json`, and the ten refused
  ones are refused in the overlay's envelope (`probe_host_stream_end_test.h`,
  `stream_end_vectors_test.h`, `protocol/native-stream-end-v1.md`). A stream
  whose renderer never began writes none. `probe_host_last_counts_test.h` ends a
  renderer that holds counts in every way there is: it is asked once, only when
  it holds something, its queue stays drained until everything is there, and what
  it still held when its queue closed is one named gap of each kind before the
  end record. `probe_host_hostile_test.h` writes the
  words of a hostile page (positions of 2^62, words moved between two reads, a
  queue it keeps full, records that name the browser or another renderer, a
  number of 2^64-1, a counter lowered after a drain pass) through the queue's
  test hooks and requires that the drain ends within its stated bounds, that
  nothing a page writes makes a loss read as none, that records left out on
  purpose go in `excluded_events` beside an exclusion record for the same
  process, and that the takes a closed queue refused are reported once; a
  watchdog ends the process with the case's name if a case does not finish. `emit_admission_test.h` compiles the
  session's admission decision and refusal ledger.
- The same host's part in a complete recording runs against a fake of the
  browser's recorder relay (`probe_host_recording_test.h`): no rings outside the
  mode, the renderer announced before its first ask, sixteen with `Configure`,
  renderer requests spaced and joined and cut to fifteen and 256 in all with the
  limit named once, one visible gap for a short, refused or unlisted renderer,
  and one give-back whether the renderer exits or the host is destroyed, also
  for a renderer that got no ring. The real relay and recorder are
  in the native probe admission check.
- The sink reclaims a guest binding once its document is gone and refuses a
  seventeenth live document explicitly; unresolved work becomes gaps when the
  capture ends; a module accepted after its observations were flushed is
  reused; and a Canvas image without the session opt-in is refused.

## Cases

The native corpus contains unique exact matches, two independent out-of-order
body/ACK matches, a stored body without a delivered ACK, a missing creator,
generated JavaScript, runtime allocating source/typed-array bytes, and a reused
request ID with distinct BrowserContexts. All sources deliberately share a URL,
so URL matching cannot distinguish them. Browser sequences are natively emitted
above `2^53`, exercising decimal-string identity preservation through JSON and UI.

Additional component assertions cover old body and old ACK completion after
same-session and different-session emitter reconfiguration, disable/re-enable,
expiry, disabled/category/disconnected admission, an invalid body, unknown MIME,
declared size and metadata limits, the 32 MiB in-flight pool (40 parallel
streams, one chunk held per open body once its frames are written, declared
lengths reserving nothing, full-pool refusal, stale abort), tee, open and data
frame refusal, incomplete bodies, generated/runtime input validation, real
receiver rejection and duplicate/unknown ACKs.

Bodies stream as version 2 frames. The socket adapter keeps each stream's
frames, with their pool shares, until a test delivers them, and replays them
byte for byte to the production receiver; an ended stream also reads as one
assembled transfer.

`manifest.json` identifies `session_dir` and cases with exact request selection
objects and `expected_artifact_ids`. `events.bin`, `artifacts.bin`, and `acks.bin`
are native output, not hand-written golden evidence. `cases.json` is expectation
metadata, never substituted into production evidence. `in-process-artifacts`
also contains independent lifecycle-test artifacts that are deliberately excluded
from the corpus sent to the optional production services.

Scripts and modules cut short (protocol/native-network-v3.md): scripts and Wasm
answers are ended through the proxy's calls in every order (an error before or
after the last byte, a stop, a closed page pipe, no end, a capture that ends) and
sent to the production receiver, whose manifest must keep every byte and say how
each ended.

Request content (protocol/native-network-v2.md): the unchanged network sink in a
content session emits `request_target` and `request_body` children of
`request_started` and hands an 816-byte JSON body, a 5 MiB body and an 8 KB
GraphQL target to the unchanged artifact sink, whose background copy the stub
thread pool runs. The production receiver retains them as sensitive
`request_body` and `request_target` artifacts; the broker stores the children.
`request-bodies.json` and `request-targets.json` name the expected joins, and
the stage checks blob bytes, digests, target prefixes and retention,
`creator_event_id` and the capture event's parent, then runs
`tools/validate-evidence-store.py` over the broker output. Component cases cover
a metadata-only session, a receiver started without `--allow-sensitive`, a
session without the Artifact category, 5,000 bodies within a byte budget, digest
dedupe, a 16 MiB prefix, the shared pool, changed and refused copies, and every
target retention state.

Read request bodies (native-network-v3.md, Request body reads): a multipart
upload with a file and a stream-body `fetch` are read through a scripted
reader that feeds the real stream, recorded when the read ends and retained by
the production receiver and broker with exact bytes and digest, created by
their deferred record. Component cases cover the 16 MiB prefix, the budget
allowance and refund, a stuck pool, incomplete and empty reads, capture end, a
missing hook, refusals and receiver refusal.

Response bodies (protocol/native-network-v3.md): the unchanged network sink,
artifact sink and `native_response_body_capture.cc` in a content session tee
JSON, gzip HTML, brotli and service-worker JSON, a fetched PNG, a chunked event
stream (two partial snapshots a second apart, then the ended body), a body
with a declared length retained as partial, an aborted prefix and
records for a 304, a redirect, a cancelled body and a skipped font. The
production receiver retains each as a sensitive `response_body` artifact
created by its `response_started` record; `response-bodies.json` names the
expected joins, which the stage checks through the receiver and broker.
`response_bodies_test.h` also covers dedupe, the byte budget and its
exhaustion, a receiver refusal refund, 50 parallel bodies, the shared pool,
16 MiB truncation, a missing completion, coding order, the capture-end
partial, media opt-in, metadata-only sessions and tee refusal. Its schedule
stage checks the partial body schedule: a two-hour stream snapshotted far
past the old limit of 15 with the age spacing and allowance held, the paced
allowance under a 1 MiB budget, the session's snapshot share and its refund,
and the 16 MiB seal that publishes a stream without a copy and names it from
every later record (truncated, exactly 16 MiB, cancelled and at capture end).
A `data:` document is kept under a name with its media type alone.
`response_body_blocks_test.h` drives bodies ORB kept from the page: with, without and
with a broken `Content-Length`, a raw response that comes after the loader's
end, an error status, and an answer that is empty because the server's was.

Each content request's provisional header block (protocol/native-network-v3.md)
takes the same sink path as a sensitive `request_headers` artifact;
`request-headers.json` names its record, and a receiver without
`--allow-sensitive` refuses it with an event joined to that record. Cookie
lists take the same sink path; the production receiver and core validator
accept the `cookie_list` kind in `tests/network_request_test.cpp`.

WebSockets (protocol/native-websocket-v1.md): the unchanged
`native_websocket_capture.cc` records scripted connections through the same two
sinks. `websocket_test.h` covers the order of the records, who closed, segments
by age and by size, wire sizes, every refusal and its count, a full pool, a
capture that ends inside a message, metadata-only sessions, a million small
messages and one of 100 MB. `websocket_fixture.h` writes the two sessions of
`tools/fixtures/native-websocket/`, which the runner sends through the
production receiver and broker, reads back with a reader of its own
(`websocket_fixture.py`), compares with what each side of every connection did,
and compares byte for byte with the committed copy. `--write-websocket-fixture`
writes that copy again.

`websocket_pump_test.h` runs the unchanged `native_websocket_pump.cc` against
scripted pipes, and `websocket_relay_test.h` the unchanged
`native_websocket_relay.cc` and `native_websocket_connection.cc` between a page
and a network service of its own. `websocket_mojo_stubs.h` is Mojo in memory for
them: remotes, receivers, close reasons, data pipes with their real capacity,
which are rings as in Mojo, watchers and timers, all on one thread. They cover an
end behind data the page has
not read, a page that takes nothing for a while and then goes on, every reason a
page gives for its end, a close from each side, a page's process that breaks the
protocol, a network service that stops, and the end of the capture with a full
recorder. There tasks run in the order of the calls.
`websocket_equal_test.h` is what holds a recorded page to the behaviour of one
that is not. It plays about 1,500 connections twice, with the relay and with the
page's pipes going to the network service directly, and compares what the script
could see and what the server got at every step: unread bytes just under and over
what one and two pipes hold, closes and losses from every side, slow readers and
slow servers, and 500 connections made of random acts. The network service is a
model there (`websocket_network_model.h`), written after
`services/network/websocket.cc` and `net/websockets/websocket_channel.cc` with
patch `0077` in it. A refresh of Chromium that changes either has to change it
too.
`websocket_relay_random_test.h` runs thousands of connections in which the pipes
have no order between them, as in Mojo: bytes and closings arrive late or in
parts. Every one is checked against what each side sent, and a failure names its
seed.

## Socket transport stages

With `--receiver`, the runner also exercises the socket boundary the corpus
replay above does not:

- The production receiver in socket mode, over a raw AF_UNIX client. A valid
  rejected frame larger than the socket buffers is discarded and answered on the
  same connection. An invalid header, a session mismatch and a body past the
  discard bound close it. Interleaved version 2 streams publish a checkpoint and
  an end with exact digests, refused stream frames keep the connection, and a
  stream open at disconnect is abandoned.
- The production receiver restarted on a store whose final manifest record was
  interrupted. The record is cut back with a stderr note and capture resumes.
- `tools/native-artifact-transport`, which compiles the unchanged production
  `native_artifact_socket_client.cc`, `native_probe_socket_client.cc` and
  `native_local_ipc_client.cc` against narrow base adapters with real threads,
  locks and task queues. The probe session and capture sinks are recording
  doubles. It drives the artifact writer against the production receiver
  through sensitive, oversize and duplicate rejections on one connection,
  interleaved streams with a refusal reported once and a silent abort, and then
  a vanished receiver that loses an open stream. It also uses a scripted older receiver that rejects
  before reading the body or closes after a rejection, and stops the writer
  during a reconnect. It drives the broker writer through a refused session, an
  overflowing mixed queue whose drops must all be counted by browser-sequenced
  gaps, and a lost artifact channel, which must arrive as an
  `artifact_channel_lost` gap. Scenarios of their own, one process each because
  the broker writer is single use, lose the broker with records in the ring and
  the spill (the `REB_TRANSPORT_LOSS` line counts them by where they were held,
  also with the spill bounded, and after a gap record already
  reported some of its refusals), quit with a stalled broker (sends everything, or
  gives up at its bound and counts what it could not send), and quit past a
  bounded spill (the browser stream's end record counts only the browser's own
  refused records). `quit_loss_tests.h` holds them.

Commit rollback and the receiver's failed-store state are covered in
`tests/artifact_test.cpp` with injected `fsync` failures.

## Deliberate limits

Chromium process/thread/time/profile types and the browser sequence allocator
are minimal adapters. The Mojo adapter feeds the real artifact stream in 64 KiB
chunks and schedules the real sink's body callback but does not test data-pipe
forwarding, backpressure, watches, or Chromium task execution. The thread-pool
adapter holds background copies until a test runs them. The request body
reader's Mojo and file glue is replaced by a scripted reader; it compiles only
in a Brave build. The artifact socket enqueue adapter allows deterministic delayed,
missing, reordered, and rejected transfers; the production socket writer's
queue, thread and reconnect behavior is covered by the transport stage instead.
Only the receiver return status creates an ACK in the normal success and
rejection cases.

The runner reports whether AF_UNIX socket creation is permitted on the current
host. An unavailable AF_UNIX boundary does not masquerade as socket coverage:
corpus service replay uses stdin even when sockets are available, and the socket
stages fail rather than skip. The transport adapters do not model Chromium's
thread restrictions or task scheduling. This is not a Brave
checkout build, a V8/Blink capture runtime, a rendered-browser UI test, or macOS
packaged-app acceptance. Those remain separate repository/Brave validation gates.
All retained bytes are authored test fixtures, never private captures.
