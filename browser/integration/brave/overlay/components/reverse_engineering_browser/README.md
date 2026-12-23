# Reverse Engineering Browser native probes

This component owns renderer-side and browser-side boundaries for native probe
events. Project-wide authorization, capture, and privacy policy is in
[`SAFETY.md`](../../../../../../SAFETY.md).

Generated Blink binding probes observe calls and property reads from an
explicit 90-interface allowlist across Canvas, WebGL, WebGPU, Web Audio,
browser, layout, font, media, Permissions, Storage, and WebRTC surfaces.
Generic DOM interfaces retain only fingerprint-relevant measurement and
capability members. V8 use counters add selected cross-engine Math functions,
Intl constructors, locale-sensitive formatting, and timezone-offset reads as
Runtime events. Generated non-Canvas bindings and V8 counters retain the first
observation of each call site per capture session so repeated timing and Math
loops cannot crowd later unique surfaces out of the bounded queue. Lower-level
Canvas and WebGL call sites also cover supported internal drawing, readback,
and capability-query paths, with overlapping generated callbacks excluded to
avoid duplicates. Each metadata event contains only a fixed operation name and
never retains arguments, text, pixels, or return values. The inactive sink path
performs one atomic emitter check and returns without allocating, blocking, or
changing the surface result.

## Inactive path

While no session is active, no hook allocates, locks, makes a system call, or
calls into V8 or the embedder, except on the paths the launch-time choices
below keep. Every other first check reads static, constant-initialized state,
and no other per-event hook touches a thread-local.
Per-thread sink state larger than a pointer is allocated on a thread's first
active use and freed when the thread exits, so the sink image's thread-local
block is 81 bytes on arm64 (it was 131 KiB). The only write to it without a
session is a V8 thread's scope, once when the thread starts. In a static build
those bytes are part of the image's one block, which every thread allocates
anyway; in a component build that store makes dyld allocate the sink
library's block for the thread.

| Hook | Cost with no session |
| --- | --- |
| Renderer sink checks, generated binding, Canvas, Web Audio and runtime operation records | One atomic load of the exported sink's field, inline |
| Renderer request start | The same load, before the URL's scheme or host is read |
| Script cookie access | One atomic load of a static member, inline |
| `TypedArray` and `ArrayBuffer` construction | Three loads in the `TypedArray` builtin (the external reference, the gate pointer, its byte) and two in the `ArrayBuffer` builtin; no runtime call or callback |
| Wasm trap | Two V8 flag tests without `--reb-wasm-br-table-dispatch` or `--reb-wasm-call-indirect-dispatch`; with either, see the launch-time choices below |
| Blink async task run and navigation kind scope | One atomic load without `--reb-request-stacks` |
| Proxied browser request | Two atomic loads when it starts; later events read only the request's own fields |
| Early-hints loader factory | Two atomic loads; the factory is built as stock |
| Factory owner scope | One atomic load in a browser that did not start capture from its command line |
| V8 thread start (document and dedicated, shared or service worker) | One thread-local store of the thread's scope, once per thread |

Three launch-time choices keep work on these paths without a session. With
`--reb-wasm-br-table-dispatch` or `--reb-wasm-call-indirect-dispatch`, which
the packaged app passes whenever the VM and Artifact categories are on, every
Liftoff function entry, return and tail call still calls a builtin, the
runtime and Blink's enabled check, and every trap walks the stack and calls
into Blink. Blink's trap and heartbeat checks then read this thread's state
slot: a function-local static, created under base's thread-local lock on the
process's first call, then a thread-local lookup. The other two keep work
because evidence from before a session depends on it. With `--reb-request-stacks` the
stack provider is installed at renderer start and never removed, so a task
run with a carried segment exchanges one thread-local word on entry and exit.
A browser the launcher starts arms the factory owner scope before its profile
exists, so each scope exchanges one thread-local owner record. Requests made
before a session still name their owner.

While capture is active, renderer operations resolve the current Blink frame
token only after the policy check. The browser-process host maps that token to
its top-level tab through live frames, then through `browser/native_tab_resolver.h`
tombstones for frames already gone. A
local Stop command closes the broker connection; the browser socket client
detects that disconnect promptly and disables every renderer host and browser
capture sink. No page script controls probe activation.

Canvas output is a separate, explicit sensitive-capture mode. When enabled for
the session, a successful `HTMLCanvasElement.toDataURL()` result of any size
becomes a `canvas_data_url` artifact linked by `creator_event_id` to the
exact readback operation. An invalid result, or one the renderer's artifact
credit cannot take (`canvas_data_url_backlog`), still produces metadata but no
artifact. Renderer code passes the output one way to the browser process;
the browser remains the only owner of the authenticated artifact connection.

Web Audio call sites observe selected graph construction, connection, source
start, offline rendering, analyser readback, and audio-buffer readback APIs.
Each event contains one fixed operation name. Audio samples, rendered buffers,
node parameters, and return values are never copied into the event record. Web
Audio uses category-mask bit `4`; disabled or expired calls return before
sequence assignment and queue insertion.

The renderer request hook records the request identifier immediately after
Chromium allocates it. The browser hook observes Brave's existing URL loader
factory and client proxies, preserving the request, initiator process, frame,
status, size, redirect, cache, and service-worker metadata needed to reconstruct
a lifecycle. While capture is enabled, the proxy resolves initiator process,
frame, and opaque BrowserContext identity on the first observed lifecycle event
and caches them for the request. This keeps completion correlated after
renderer exit, disambiguates profile-local Brave request IDs, and adds no work
to the inactive path.

An authorized session registers a non-blocking, non-throwing emitter that
copies the fixed 320-byte record into a bounded shared-memory queue. Each
renderer has one multi-producer queue because probes can run on its render
thread and worker threads. Mojo carries session configuration and coalesced
wake-ups while event records remain in shared memory. Session configuration
includes an immutable category bitmask and a monotonic expiration deadline.
The browser creates each admitted renderer's host when the process launches
and requests the renderer's configuration client on that process's IPC
channel (Brave patch `0025`). Navigation commits travel on the same channel,
so a configuration sent before a commit is applied before that document runs
its first script; a renderer started for a page captures the page from its
first inline script. The renderer's own host connection binds to that host
once it runs.
Renderer and browser-process sinks check both values before queue insertion,
and the browser session checks them again before socket delivery. The
browser-side session starts only after its Unix-socket client authenticates to
the local event broker. It uses another bounded queue and a dedicated writer
thread, so network and renderer capture paths never wait for the socket.
The shared renderer sink uses only its injected emitter callback, which reports
admitted, policy-rejected or queue-full status. The sink never links back into
the renderer transport; queue-full status keeps dispatch loss accounting from
counting a ring rejection twice.
The renderer queue is closed when its stream ends (version 5 of the queue
adds the closed bit, the sequence words and the counts of takes a closed queue
refused, in the former header padding, so the size is unchanged; version 6 adds
the page's word of what it holds back for a later record, its
[last counts](../../../../../../protocol/native-stream-end-v1.md#the-last-counts)).
`common/native_held_counts.h` names the three kinds and the gap that each leaves
when it is lost. While the word is not 0 the browser asks the page process for
them before it closes the queue of a capture stopped by hand or ends that
process, for as long as `common/native_ending_wait.h` allows. A record that a full ring refused and whose loss the drop count does not
explain, such as a reason that is given once, is kept in
`renderer/native_held_records.h` until the ring has room or the last counts are
written. The browser then
recovers the records published behind a slot whose writer died, counts each slot claimed and never published, and
writes the stream's `capture_stream_end` record
([`protocol/native-stream-end-v1.md`](../../../../../../protocol/native-stream-end-v1.md)).
The live consumer is unchanged while the queue is open, because a slot can be
unpublished for a moment. `common/native_sequence_counter.h` is the page
process's one sequence counter: every number comes from a word in the queue's
shared memory, taken with one `fetch_add` and never waiting, so the browser
knows the last number of a stream whose process died (the number `Close()`
returns is the only exact one; a take refused after it still moves the word) and
what became of each number (stored, refused by a full ring, turned away at
admission, sent over Mojo, or never published). The browser reads every other
word and slot a page can write as a claim with a bound that no page value can
move (the table in
[`protocol/native-stream-end-v1.md`](../../../../../../protocol/native-stream-end-v1.md)),
refuses a popped record that names another process, and ends every stream with a
`session_expired` record when the session's deadline timer
(`common/native_session_expiry.h`, started by `NativeProbeSession::StartSession`)
runs before the broker stops reading. `common/native_stream_ledger.h` turns those words and
what the browser itself counted into the end record's figures, treating every
page-written word as a claim. `common/native_emit_admission.h` is what the
session does with a record it is asked to emit, and counts the records it turns
away for their own stream. At a clean quit
`NativeProbeSocketClient::FlushAtQuit` (Brave patch `0025-flush-native-capture-at-quit`)
stops the session, drains every ring, sends the queue and the spill, writes the
browser stream's own end record last and closes the connection, polling for at
most three seconds. `tools/check-native-transport-loss.sh` kills writers at every
step of taking a number, writing and publishing against the real queue; the
numbers it prints are in `tools/native-transport-loss/README.md`.
Both event queues reuse 8,192 slots (3,146,048 bytes per queue); that capacity is
an in-flight bound, not a lifetime limit on captured events. A full queue drops
without blocking and preserves visible, saturating drop accounting. The larger
bound adds burst headroom; it does not prove a public-demo load is lossless.
The component test retains 4,096 synthetic Canvas calls without coalescing and
rejects legacy/wrong-size mappings. Both browser and renderer must be rebuilt;
the transport checks exact mapping bytes before reading the queue's version,
record size and capacity. A producer that stays ahead of the consumer can still
drop. Rebuilt-browser runtime acceptance is separate. Coalesced
wake-ups use an acquire/release exchange on every announcement and clear: a
producer racing with the consumer's empty check either becomes visible to that
check or owns a new wake-up. A load-only already-pending shortcut can strand an
event without a notification, even when the queue has free space.

`make demo && build/reb-event-demo` exercises capacity, weighted drops,
saturation, slot reuse, and the concurrent notification handoff using the same
native queue as the renderer. `build/reb-event-demo --queue-iterations 5000000`
extends the handoff stress run and bounded batch throughput measurement. These
synthetic checks do not launch a browser, enable capture, or prove performance
inside a built Brave application.

Payload capture is limited to a bounded metadata prefix. Network request
prefixes contain only the method and destination host. Fragments and URL
credentials are never captured. Every admitted request
also gets a `request_body` child record from `browser/native_network_capture_sink.cc`
with the body's kind, length and normalized content type; a Metadata only
session hashes an in-memory body whole on a worker and records the digest
without the bytes. Only with `--reb-capture-request-content` does the sink also
emit `request_target` children (path and query, 116-byte prefix plus original
length) for starts and redirects, hand longer targets to
`NativeArtifactCaptureSink::CaptureRequestContent` as sensitive `request_target`
artifacts, and read every body whole: Brave patch
`0019-tee-native-request-bodies` hands it to
`browser/native_request_body_reader.cc`, which reads it on a background
sequence (a stream part through a forwarding tee getter), streams it to the
receiver as a sensitive `request_body` artifact and records it when the read
ends. No size limit or session byte budget applies; the receiver's disk reserve
refuses what would fill the store's volume, and that refusal is its own state.
Brave patch `0027-hold-requests-for-body-reads` holds a request whose body is
read or hashed apart from it until that ends, so the browser never keeps a body
past its request. A content session keeps a password form post like any other
body and marks it `credential_form`; a Metadata only session keeps neither its
bytes nor a digest. The wire and limits are in
[Native network v2](../../../../../../protocol/native-network-v2.md) and
[v3](../../../../../../protocol/native-network-v3.md#request-body-reads).
Every network body streams to the receiver through
`browser/native_artifact_stream.cc` in data frames of at most 64 KiB, so the
in-flight pool bounds bytes in flight rather than bodies
([artifact channel v2](../../../../../../docs/architecture/artifact-transfer-channel.md#streamed-artifacts-version-2)).
An artifact a renderer hands over waits for room in that pool the same way,
whatever its size: a large one is streamed from the renderer's buffer, and one of
at most 64 KiB is sent whole once there is room. The renderer's 256 MiB artifact
credit stays charged while it waits, so it bounds what can wait. Only content
that nothing else bounds, such as a header block, is refused by a full pool, with
`active_memory_limit`.

`--reb-complete-recording` is the opt-in mode for a recording that must not
lose a record. It takes effect only beside `--reb-capture-request-content`,
reaches each renderer in `NativeProbeClient.Configure`, and is read through
`NativeProbeSink::IsCompleteRecording()`. Only code behind that check may make
a page wait for room. Every other session keeps counting what it drops.
In that mode each renderer thread also writes its own recording stream to a ring
file the recorder service made: `browser/native_recording_relay.*` fetches the
rings, `browser/native_probe_host.cc` sends them, and
`renderer/native_recording_sink.*` claims one per isolate and installs V8's sink
over it. The path, with the limits that keep a page from hanging, is in the
[Brave integration guide](../../../README.md#native-recording-stream-opt-in-in-progress).

A CORS preflight, which the network service sends itself, is a request of its
own that names the one it was sent for
(`browser/native_network_capture_preflights.cc`, Chromium patch `0079`,
[contract](../../../../../../protocol/native-network-v3.md#cors-preflights)).

Request records carry a scheme class (`common/native_network_scope.h`).
Renderers count `chrome:`, `devtools:` and other internal-scheme requests in
the shared queue instead of recording them, and the session does not admit
WebUI renderer processes: WebUI bindings, or a process lock to an internal
scheme (`browser/native_capture_scope.h`, Chromium patch
`0035-expose-process-lock-scheme`). The proxy counts internal-scheme loads it
sees and the requests WebUI renderers send through it. The browser reports
all of them as `capture_exclusion` records unless
`--reb-capture-browser-internal` is set. Chromium patch
`0026-finish-renderer-answered-requests` keeps a `renderer/native_renderer_request.h`
value in Blink's loader so `data:`, `blob:` and service-worker answers get a
renderer completion. Chromium patch `0038-record-synchronous-requests-on-calling-thread`
records a synchronous load's start on its calling thread and hands it to the
pool thread that sends it. Chromium patch `0039-finish-service-worker-ends` has
`content::ServiceWorkerSubresourceLoader` finish a request it ends without a
response, race network requests included, through
`renderer/native_service_worker_starts.h`: 1,024 sequence-locked slots of
recorded http(s) starts indexed by the request ID's low 10 bits. Chromium patch
`0080-record-worker-answers-late-callers-and-refusals` has the same class hand each answer
it sends to the page to `renderer/native_service_worker_answer.h`, which sends
its headers and a copy of its body to the browser over
`NativeProbeHost.CaptureServiceWorkerAnswer`;
`browser/native_network_capture_answers.cc` records them as a response of the
page's request. Chromium patch
`0040-record-memory-cache-reuse` records each
`ResourceFetcher::DidLoadResourceFromMemoryCache` in an ordinary page as a
`memory_cache_reuse` record once the sink admits it, every one, with those of
pages that are not ordinary counted in the queue as class 71 (queue version 4
added that counter).
Chromium patch `0062-name-memory-cache-reuse-sources` passes the reused
resource's `ResourceResponse::RequestId()`, the renderer request that loaded
it, which the record (payload version 2) names through its initiator fields.
Chromium patch `0065-record-whole-memory-cache-targets` converts the whole
http(s) target in a content session; the sink sends a target past the inline
prefix to the browser over `NativeProbeHost.CaptureRendererTarget`, which
drains the parent first and keeps the target as the child's artifact.
See [Native network v3](../../../../../../protocol/native-network-v3.md).

Each request names the tab that caused it. Brave patch
`0017-link-requests-to-tab-owners` records a factory's tab when it is created;
Brave patch `0020-scope-native-proxy-factories` moves that decision to
`browser/native_factory_scope.h`, which counts DevTools, extension-worker,
WebUI and browser prefetch factories instead of recording them, decides once
per request (Brave patch `0022`, after the capture state) whether a service
worker no page used is counted, sharing that answer with the drain for a
renderer-issued request and for a script a starting worker imports through its
new-scripts bundle (the drain decides a memory-cache reuse alone), and records
extension workers under their extension id with
`--reb-capture-extension-traffic`. Frameless factories read the owner content
scopes around their creation through the `factory_owner_hook` component:
a nested worker's ancestor document (Chromium patch
`0036-name-frameless-script-fetch-owners`), a service-worker job's cause and
the version it updates or a starting worker's version, also around the
bundles DevTools Fetch interception replaces (`0045`), an early-hints
navigation's main frame (`0043`) and a browser-initiated prefetch's page
(`0044`). A job also notes the version it starts, so that version's fetches
link to its registrant tabs, and a starting worker names its token with its
factories. Brave patch `0021` attaches only an observing proxy, a handler that
changes nothing, to the early-hints factory and only while capture runs, so
Shields and extensions never act on those preloads. Capture still gives them a
`reb-` DevTools ID and a teed body in content sessions, a hop through the UI
thread, and `ERR_UNSAFE_REDIRECT` for an unsafe redirect stock Chromium leaves
stalled; none is visible to the page or the server beyond timing (see
[early hints are observed only](../../../../../../protocol/native-network-v3.md#early-hints-are-observed-only)). Chromium patch `0042`
names a worklet's creating document through `renderer/native_fetch_owner.h`.
Chromium patch `0027-record-renderer-fetch-owners` scopes the fetch's own
document or worker (`renderer/native_fetch_owner.h`) around `SendAsync`, so
`request_initiated` carries a loader kind and that owner. `browser/native_tab_registry.h`
feeds `NativeTabResolver` from the dedicated, shared and service worker
services; the drain links worker requests to `tab_set` records with one
`request_tab_link` each and counts the records of service workers no page
used. See
[request owners and tabs](../../../../../../protocol/native-network-v3.md#request-owners-and-tabs).

Content sessions also record header blocks
([Native network v3](../../../../../../protocol/native-network-v3.md)): the
provisional `ResourceRequest` headers at start, the response head's headers at
every redirect and response, and, through `common/native_network_headers_hook.h`,
the headers the network stack sent and 103 Early Hints. The proxy gives a
request without a DevTools ID `reb-<request_id>` so the network service
reports them (Brave patch `0018-capture-native-network-headers`), and Chromium
patch `0025-forward-native-network-headers` forwards content's DevToolsObserver
calls to the `network_headers_hook` component before DevTools dispatch. The
same calls carry the sent and received cookie lists with each cookie's
inclusion status; the sink records one `cookie_list` per hop and direction.
Chromium patch `0058-observe-early-hints-preload-headers` asks the hook's
`NativeNetworkHeadersObserved` (a current content session with the Network
category, before its expiry) before giving the early-hints preload factory an
agentless observer, so that factory is built unchanged outside such a session.
A redirect past the limit or to an invalid URL ends its request without the raw
answer a followed one has; Chromium patch `0083-record-answers-the-network-stack-refuses`
has the network service report it for a `reb-` request, so a DevTools session
sees what it always saw. Whether a redirect's target was ever asked for only the
proxy knows: Brave patch `0032-say-when-a-redirect-is-not-followed` keeps that and
adds `; redirect_not_followed` to the end of a request that stopped at one
([redirects that are not followed](../../../../../../protocol/native-network-v3.md#redirects-that-are-not-followed)).
Header blocks and cookie lists take shares of the same in-flight pool. In the
renderer, `renderer/native_script_cookie_sink.h` records `document.cookie` and
Cookie Store API calls from Chromium patch `0028-record-script-cookie-access`,
enabled only by the content gate `NativeProbeClient::Configure` carries, with
the innermost script frame from `renderer/native_script_position.h`. A
`document.cookie` read records each cookie name the returned string holds, at
most 360 per read with the rest counted, and reads aggregate per frame, script
position and name in a 4,096-key table allocated only for a content-capture
configuration.

Large artifact bytes use the separate 128-byte framed contract and 32-byte
acknowledgment in `common/native_artifact_header.h`. Only the browser-process
bridge owns that receiver connection. JavaScript and WASM response bodies are
streamed whole, at any length, by an asynchronous Mojo tee, in frames of at
most 64 KiB with an incremental SHA-256. Tees, request content and renderer
content share the 32 MiB in-flight pool in
`common/native_artifact_memory_pool.h`, charged with each queued data frame and
returned when the writer drops it; a stream that finds the pool full waits for
it to drain. Compiled script source that no response body carries, WASM
byte-buffer API inputs, the modules Wasm observations and guest captures
carry, runtime buffers, Canvas images and stack script sources use a separate
one-way Mojo submission of any size, charged to a 256 MiB renderer credit that
the browser returns once it no longer holds the buffer; see
[native compiled scripts](../../../../../../protocol/native-compiled-scripts-v3.md).
Blink tells the record where a compile came from through
`renderer/native_compiled_script_scope.h`: a scope on the stack names the
origin, the fetching request and, for an inline handler, the attribute and what
it could see, and `NativeApplyCompiledScriptOrigin` copies it into the record
the V8 callback fills. A scope is a few words on the stack and exists only while
capture is enabled.
The browser copies renderer-owned shared memory before validation and records
the stable execution context plus exact capture origin. A dedicated writer
thread drains the pool's frames to the authenticated artifact socket.
Successful evidence is emitted only after receiver acknowledgment; every local
or remote rejection becomes an `artifact_capture_failed` event. Artifact bytes
do not enter the renderer event ring. Other response bodies need request
content capture: `browser/native_response_body_capture.cc` takes them from the
same tee, joins each to its loader completion, retains it as a sensitive
`response_body` artifact deduplicated by SHA-256, and writes a
`response_body` record (type 33) for every outcome, from
`common/native_network_response_body.h`. A body that Chromium's Opaque Response
Blocking kept from the page is told from an empty one in
`browser/native_network_capture_blocked.cc`, with the size the server
announced. See
[Native network v3](../../../../../../protocol/native-network-v3.md) and
[`SAFETY.md`](../../../../../../SAFETY.md).

The messages of a WebSocket pass through `browser/native_websocket_connection.cc`
on their way between the page and the network service, only while a session
records them (`browser/native_websocket_relay.cc`). `browser/native_websocket_capture.cc` writes them to a log per connection,
stored in segments as `websocket_messages` artifacts. See the
[integration guide](../../../README.md#websockets) and
[Native WebSocket records](../../../../../../protocol/native-websocket-v1.md).

Bounded VM investigation metadata uses `NativeVmFindingPayload` from
`common/native_vm_finding.h` inside the existing event record. The record keeps
interpreter, guest program, invocation, host binding, hypothesis, and coverage
findings distinct. Guest bytes remain in the artifact channel and are linked by
artifact ID instead of being copied through the renderer queue.
`NativeVmDispatchSamplePayload` adds a fixed 128-byte dispatch-sample ABI.
`RecordVmDispatchSample` copies one caller-supplied observation into the probe
queue and admits at most 16 samples per capture configuration. Observations
past that budget, and samples whose emit is rejected before the queue, stay on
a counter. `PublishVmDispatchBudgetGap` writes one `vm`/`gap` record whose
decimal payload is the exact unreported count and whose artifact id is the
interpreter. The sink writes it before its next record, and `WriteHeldCounts`
writes it and the held invocation gaps of a page that makes none before the
stream ends. A full probe queue still counts its own drops and returns the
budget slot so a later observation can be retained. The dispatch writer copies
the observation it is given and does not call `Debug::SetBreakPoint`. Opt-in
callers are the owned register interpreter and two captured-byte shapes.
`EnableOwnedRegisterSampling` arms `owned-register-v1`.
`EnableJavaScriptSwitchSampling` arms `javascript-switch-dispatch-v1`, which
`CaptureRuntimeTypedArray` runs on the checkpoint bytes before the artifact
size gate. `EnableWasmBrTableSampling` arms `wasm-br-table-dispatch-v1`.
Chromium patch `0016-sample-wasm-br-table-dispatch.patch` passes module bytes
to `ObserveCapturedWasmModule` before artifact capture is gated. Each shape
emits one invocation finding and then calls `RecordVmDispatchSample` for every
committed step. The 16-sample budget becomes one vm gap, a full probe queue
keeps its own drop count, and a 32-step walk that has not halted counts one
extra loss. Reconfigure clears every opt-in. Ignition, Liftoff, and TurboFan
are not sampled. A rebuilt browser still needs the Wasm patch applied and a
live page run before those program counters are browser evidence.
`wasm_execution_outcome` (event 27) is the trap or still-executing follow-up
for one host-visible call. The five-second deadline records the call. The
main isolate is nudged with `RequestInterrupt`, which does not terminate it.
An explicit in-process interrupt traps the call. The browser UI cannot send
that interrupt on the current mojo pipe. The engine edits are V8 patch
`0013-record-wasm-execution-outcomes` and Chromium patch
`0023-record-wasm-execution-outcomes`. See
[execution outcomes](../../../../../../protocol/native-wasm-dispatch-v1.md#execution-outcomes).
`wasm_dispatch_overflow` (event 28) and `wasm_indirect_overflow` (event 29)
are compact identities for a sample a function, module, call-site, or the
16-record stream budget refused. The renderer hook stays enabled past that
cap until the omitted counter saturates. `reset_wasm_sample_budgets` publishes
the pending omitted count and starts a new ring. See
[overflow identities](../../../../../../protocol/native-wasm-dispatch-v1.md#overflow-identities).
Full Wasm records do not use the probe queue: each renderer thread sends them
to `NativeProbeHost` in `CaptureWasmRecords` batches of up to 512, flushed
when the recording task ends, before the thread's next other message, and by the
IO thread at most 20 ms after the batch's first record. See
[batches](../../../../../../protocol/native-wasm-dispatch-v1.md#producer-and-identity).
See the [capability boundary and acceptance gates](../../../../../../protocol/vm-opcode-workspace-v2.md#native-browser-capability-boundary).
The VM category also permits snapshots, from 32 bytes and with no maximum, of
runtime-created `ArrayBuffer`, `Uint8Array`, `Uint16Array`, and `Uint32Array`
data. The V8 hook uses an embedder callback and never wraps JavaScript
constructors. Snapshots have no count limit, one for each content of a script;
the buffers waiting for one task checkpoint are bounded by 256 MiB of what they
keep alive (`common/native_runtime_snapshot_queue.h`), and all bytes use the existing
bounded artifact transfer queue.

Native JavaScript dispatch observations (`js_dispatch_observation`, event 21)
use `common/native_js_dispatch.h` for the 128-byte payload and the fixed 44-byte
site records, and `common/native_js_dispatch_sites.h` for the browser-side
canonical site file. The shapes that file may name are spelled in the
`LOG(ERROR)` of `browser/native_probe_session.cc`, which the launcher searches
the browser for before it passes a file with the newer ones; keep the two
together. The renderer sink exposes a pulled epoch and an
allocation-free admission predicate to V8, never calls the frame-id provider on
that path, and gives every dispatch of up to 256 sites its site's next ordinal on that thread
before emitting through the ordinary ring. A full ring keeps its drop count and
leaves the ordinal missing; emitter, invalid-input, compiled-before-arming and
activation-ID refusals are coalesced gaps. See the
[contract](../../../../../../protocol/native-js-dispatch-v1.md).

Native JavaScript invocation records (`js_invocation_start`,
`js_invocation_settle` and `js_invocation_request`, events 24 to 26) use
`common/native_js_invocation.h` for the payloads and the 44-byte
function-entry site records (shape 3), and `common/native_js_invocation_sites.h`
for the browser-side site file. The sink keeps every site in a table of
doubling segments named by a u32 slot, records every start with its site's
next ordinal, tells V8 whether it recorded each start so
V8 settles only those, and gives each request record the configuration's next
ordinal; settles carry a digest only under the session's opt-in. It reads the current
invocation through a provider Blink installs, for Wasm `br_table` and
`call_indirect` observations, guest invocation markers and loader requests.
See the [contract](../../../../../../protocol/native-js-invocation-v1.md).

Request initiator stacks (`request_initiator_stack` and `script_identity`,
events 34 and 35) use `common/native_request_stack.h` for the records and
`renderer/native_request_stack.{h,cc}` for the walk: Blink installs the
provider only under `--reb-request-stacks`, the sink sends each new stack once
as a `stack` artifact and each new script's source once. The same walk records
script navigations (event 46) and async task scheduling stacks (event 48) with
their task chain; `renderer/native_request_stack_blink.h` holds the Blink-side
hooks and `common/native_navigation_initiator_hook.h` carries a navigation's
renderer stack to the browser link (event 47). Every table belongs to one
thread: the document main thread and each dedicated, shared and service worker
are named without allocating, and get their own tables at their first walk
or message receipt while capture is active (every worker its own; a
schedule or post with no script running makes none), so later walks take
no lock; only the call that makes the tables, detach and the transport's
routing of a browser refusal to its owning thread take the registry lock.
`common/native_request_stack.h` also defines the task origin a posted message
carries and validates it as untrusted input, and the sink records promise
registrations under `--reb-promise-stacks`. `script_cookie` records name the
same thread scope (`common/native_network_cookies.h`). See the
[contract](../../../../../../protocol/native-network-v3.md).

Renderer code never writes files or sockets directly.

The dedicated-worker source foundation uses a separate, dormant process-wide
pool: four 2 MiB slots for one explicitly selected worker, allocated only on the
control path. Native compile hooks have no production activation caller yet;
CDP extraction remains unchanged. See the
[worker-source contract](../../../../../../protocol/native-worker-source-v1.md)
for encoding, sensitive approval, exact identity, loss reporting, unsupported
shared/service workers, and the missing browser/IPC/API acceptance gates.

The current event envelope does not yet carry a trustworthy origin identity,
so origin allowlisting is intentionally not inferred from bounded payload text.

### Network artifact creator identity

Accepted network-body artifacts emit `artifact_captured.parent_event_id` naming
the browser's actual `response_started` sequence, identical to the manifest's
`creator_event_id`. Request-body artifacts name their `request_body` record the
same way, and that record names its `request_started` parent. The artifact sink keeps its admission session and generation
across body completion and transfer acknowledgement. Reconfiguration, including
reactivation with the same numeric session ID, retires old callbacks; they cannot
enqueue late bodies or report an old ACK under the new session. Bytes already
enqueued are not retractable, so downstream exact linkage requires the retained
successful capture event as well as the manifest and response. Generated/runtime
artifacts never inherit this network parent relation.

`make native-artifact-capture-check` compiles the actual network/artifact sinks
against narrow platform/Mojo adapters, then uses the production receiver, event
broker and VM analyzer. This is component-pipeline evidence, not proof of Mojo
forwarding, Chromium compilation, or a matched-browser end-to-end run.
