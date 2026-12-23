# Shared Protocol

This directory owns contracts shared across the browser, event broker, and
research UI. Authorization, capture, and privacy rules are defined in
[`SAFETY.md`](../SAFETY.md).

[WASM Inspection v2](wasm-inspection-v2.md) defines paged static inspection
of a module of any size, its Find, and its original-byte coordinates.

[Wasm function names v1](wasm-function-names-v1.md) defines researcher names
for Wasm functions, keyed by module SHA-256 and full function index, and their
join into every agent-facing Wasm read.

[Wasm annotations v1](wasm-annotations-v1.md) defines the store of those names
and of comments on functions and instructions: one file per module, one entry
per write for many writers, bulk writes, paged reads, and carrying annotations
to another build of a module.

[WASM run v1](wasm-run-v1.md) defines confirmed offline execution of one
function of a captured module in a stubbed interpreter, its limits and named
outcomes, and the derived run records it stores.

[VM states v1](vm-states-v1.md) defines `states.bin`, in which a replay writes what a
guest VM held at every dispatch, as the changes from one to the next. The lines of
`values.jsonl`, `reb-replayed-values-v1`, are made of it and are described with
[the replay tool](../docs/product/replay-tool-v1.md#the-lines).

[WASM module diff v1](wasm-module-diff-v1.md) defines function fingerprints and
the static function matching between two captured modules.

[Artifact map v1](artifact-map-v1.md) defines the fixed-size whole-artifact
entropy and kind summary behind the Sources Map view.

[Live Wasm inspection v1](live-wasm-inspection-v1.md) (retired with CDP) defined
confirmed Object Lab and attached-page memory inspection.
[Live Wasm instance commands v1](live-wasm-instance-v1.md) is the separate
confirmed socket for a bounded memory read or write and for calling an export
or function index on the instance dispatch capture is already attached to.

[Paused import-object map v1](paused-import-object-v1.md) (retired with CDP)
defined the getProperties-only host import map.

[JavaScript Source Facts v2](javascript-source-facts-v2.md) defines exact-artifact
lexical binding/effect analysis of a whole artifact of any size, its paged and
filtered rows, original-byte ranges and explicit unknown coverage.

[Source format v2](source-format-v2.md) defines the Prettier-style JavaScript
layout that changes only whitespace, its fidelity checks and limits.

[Native Console v2](native-console-v2.md) defines the opt-in mutable console,
its disposable browser ownership and live binding.

[Native Console v3](native-console-v3.md) adds the separately armed
document-start script experiment: exact origin and frame-kind rules, main-world
injection before a new document's own scripts, and page-JavaScript output that
never becomes evidence.

[Native Console v4](native-console-v4.md) carries every Console source, value,
message, listing, document-start record and transcript entry whole, pages
drained reads, ends the connection's lifetime, and lists the bounds that
remain.

[Broker refusal v1](broker-refusal-v1.md) defines the record the event broker
stores in place of one it refused at validation: the reason, the refused
header fields as read, never the refused bytes, and how it closes the refused
record's sequence hole.

[Capture completeness v1](capture-completeness-v1.md) defines how a stored
session says whether it holds everything its capture produced: the browser's
`capture_stream_end` record (type 54) with each stream's first and last
sequence number and its drop, burned, refused and unpublished counts, the stop
records the broker and the receiver write as their last act and how the broker
drains a connected browser before it writes its own, the launcher's capture
configuration, the clear journal, and the verdict and cause codes computed
from them.

[Native debugger pause v1](native-debugger-pause-v1.md) defines the pausing
debugger: its command socket, the one confirmed document, breakpoints,
stepping, bounded ephemeral paused values, the visible lease that resumes a
page it would otherwise leave stopped, and what a browser implementation has
to do. Brave implements that peer since v0.6.0, for a session that turns the
pausing debugger on; in any other session the backend reports it
unsupported and refuses every action.

[Private cookie import v1](cookie-import-v1.md) defines the user-operated explicit
Chrome/Firefox export workflow, strict semantic refusals, separate off-record
browser context and confirmation/clear/disposal boundaries.

[Native Worker Source v1](native-worker-source-v1.md) describes the dormant
dedicated-worker source queue, pinned hooks, and blockers to production activation.

[Native Worker Transfer v1](native-worker-transfer-v1.md) describes the dormant
browser-owned authority, acknowledged bounded metadata transfer, and unbound Mojo
contract.

[Native proxy containers v1](native-proxy-containers-v1.md) defines the
preparation-only native policy and group ownership contract. Browser routing
and UI activation remain unavailable pending the documented browser gates.

[Owned native VM fixture v1](native-vm-fixture-v1.md) defines the cooperative
local recorder and deterministic fixture export. Browser capture and VM-view
ingestion are not implemented by that contract.

[Literal marker fuzz workflow v1](marker-fuzz-v1.md) defines offline reviewed
plans only. Browser/Repeater execution is removed and its CLI fails closed.

[VM analysis packs v1](vm-analysis-pack-v1.md) defines inert relevance overlays
and conservative offline comparison of exact workspace v2 documents.

[Native Wasm guest observations v1](native-wasm-guest-v1.md) defines native
adapter-bound PC/memory observations, exact synchronous host parents, and explicit
verification limits.

## Two representations

1. Native hot paths use the fixed 320-byte C++ `EventRecord` in
   `include/reb/event.hpp`.
2. The browser-process broker expands that record into a versioned transport
   message for local IPC.

The first transport schema is implemented by `EventToJson`. Each JSONL record
preserves protocol version, sequence number, process, thread, frame, navigation,
artifact, parent event, request, browser context, and initiator identifiers,
HTTP status, transfer sizes, resource type, flags, monotonic timestamp,
category, type, payload length, and the bounded inline payload as hexadecimal
bytes. Hex encoding prevents untrusted page bytes from being interpreted as
markup or text by downstream clients.

Protocol v2 encodes every signed or unsigned 64-bit field as a canonical
base-10 JSON string. This preserves exact identifiers, sequence numbers,
timestamps, and byte counts in clients whose JSON number type cannot represent
all 64-bit integers. Smaller integer fields remain JSON numbers. The native
header and record have explicit zero-valued reserved fields and no implicit
padding, so raw record transfer cannot expose indeterminate bytes.

Protocol v3 assigns the former 32-bit `reserved0` slot to `tab_id` without
changing the 144-byte header or 320-byte record sizes. Browser network events
use Chromium's browser-global top-level `FrameTreeNodeId`; zero means the
event could not be attributed to a tab. This identifier is session-local and
contains no title, URL, profile path, or page content. Version 2 evidence
remains readable and is presented as unattributed.

Browser network events carry both 64-bit halves of Chromium's opaque
`BrowserContext::UniqueToken()`. The full token plus the browser-process request
identifier disambiguates independent per-profile Brave request-ID generators.
Non-browser events use zero for both halves. The token is session-local opaque
correlation metadata and does not expose a profile path or captured content.

For network events, `resource_type` carries the integral value from the pinned
Chromium `blink::mojom::ResourceType` contract, which readers class from
`apps/research-ui/evidence_models_chromium.js`; `make lint` fails when the pin
moves past that list. Browser adapters must translate or version this field if
upstream changes the number of a value. Protocol v2 uses value 13
for XMLHttpRequest. A session names its browser's version
([the capture configuration](capture-completeness-v1.md#the-capture-configuration)),
and the readers say so when it is of another Chromium than the list
(`chromium_names_of_another_version` in the session summary).

Default network payload prefixes contain only the request method and
destination host. URL paths, queries, fragments, credentials, headers,
cookies, and bodies require a separate visibly enabled sensitive-capture mode.
[Native network v2](native-network-v2.md) defines that mode for requests: event
types 22 `request_body` (always, with Network: body length, normalized content
type, SHA-256, kind and capture state) and 23 `request_target` (only with
request content capture: path and query), both exact children of a lifecycle
record, plus the sensitive `request_body` and `request_target` artifact kinds
for whole bodies and full targets. Fragments and URL credentials are still not recorded.
[Native network v3](native-network-v3.md) adds the envelope's `scheme_class`
byte on request records, type 36 `capture_exclusion` for counted
browser-internal exclusions, and renderer completions for requests the browser
proxy never sees. It also adds the `loader_kind` byte, type 37 `tab_set` and
type 38 `request_tab_link`, which link every request to the tab that caused it,
and type 50 `request_extension_link` for extension traffic recorded by opt-in.
In content sessions it adds type 33 `response_body`, the child of
`response_started` that names a sensitive `response_body` artifact or says why
none exists; types 30 `request_headers` and 31 `response_headers` and their
sensitive header block artifacts, one per hop and source; type 32
`cookie_list` (sent and received cookies per hop with inclusion status, and
the sensitive `cookie_list` artifact); and type 39 `script_cookie`
(`document.cookie` and Cookie Store API calls).
[Request index v2](request-index-v2.md) defines the backend's one-row-per-request
index of a whole session, its private database beside the store and
`GET /api/requests`, which Traffic pages instead of the newest network window.
[Flow graph v2](flow-graph-v2.md) folds every recorded stack of a session into
one graph across realms, JavaScript, eval and Wasm for the Flow workspace's
Graph pane: every record, folded forward and paged by node
(`GET /api/flow-graph`), with the stacks through a node or a request served on
demand (`GET /api/flow-graph/paths`).
[Graph layout](http-api.md#graph-layout) (`graph-layout-v1`,
`POST /api/graph-layout`) returns node corners and edge routes from the
vendored Triskel engine for graphs the UI sends.

Renderer-to-browser delivery uses exact 320-byte `EventRecord` objects in a
bounded shared-memory queue. Mojo carries session lifecycle and coalesced
wake-ups, not individual events. The initial configuration carries a nonzero
category bitmask and a monotonic expiration deadline. Both renderer and browser
capture boundaries reject disabled or expired events before enqueueing them.
Browser-to-broker delivery uses the same exact records over a user-only Unix
socket. Before records are accepted, Brave sends
a fixed 64-byte hello containing the IPC magic, version, size, session ID, and
a 256-bit token loaded from a user-owned mode-0600 file. The broker compares the
token in constant time and rejects records whose session differs from the
authenticated connection. The broker independently applies the same category
mask before sequence accounting or storage, and closes the session at its own
monotonic deadline.
When a renderer queue drops records, the browser emits a `gap` record after it
drains the retained batch, and on every pass after that, whether or not the
pass popped anything: a full ring whose head slot is stuck pops nothing, and
its refused pushes wake no one. Its UTF-8 decimal payload is the number of newly
dropped records. The gap record repeats the last retained sequence number of
that renderer's stream so it does not hide the missing sequence range from
broker accounting; a stream with no retained record takes the browser's own next
number. A slot a writer claimed and never published, found when the stream is
closed, is counted as `unpublished_events` in the stream's end record.
When a renderer's stream ends, because the session stopped, a new configuration
replaced it, or the process exited, the browser closes the renderer's queue,
drains it, and writes one `capture_stream_end` record (event type 54) with the
first and last sequence number the stream issued and what became of every
number between them. The renderer takes its numbers from a counter in the
queue's shared memory, so the last one is exact even when the process was
killed. The layout is in `protocol/capture-completeness-v1.md`; what each native
stream puts in it, what the browser reads from the shared queue and the bound on
each value a page can write there, how a session's deadline ends its streams, and
which records the browser leaves out on purpose (`excluded_events`) is in
[`native-stream-end-v1.md`](native-stream-end-v1.md).
The browser's own broker queue mixes every process's records, so its drops
cannot be charged to one renderer stream. Its `gap` record is a browser record:
it carries the browser process ID, takes the next browser sequence number, names
the category of the most recently dropped record, and is sent on the writer's
next wake-up whether or not other records follow. The dropped records' own
streams still show their missing sequence numbers.

## Large artifact transfer

Large JavaScript files, WASM modules, source maps, explicitly approved response
and request bodies, and explicitly approved Canvas data URLs never use `EventRecord`, the
renderer ring, or the broker event queue. They use the separate version 1
artifact stream defined by
`include/reb/artifact.hpp`. Its fixed 128-byte header carries kind, byte count,
correlation identifiers, execution-context and capture-origin provenance,
metadata lengths, and an optional expected SHA-256, followed by bounded URL,
MIME, and original-content byte ranges. Version 1 readers accept legacy
manifests that predate the runtime provenance fields.

Authenticated socket mode adds a fixed 32-byte acknowledgment after each
frame. The receiver identifies the artifact and reports an accepted, invalid,
too-large, policy, conflict, or I/O status only after storage processing is
complete. Browser capture reports `artifact_captured` after an accepted
acknowledgment and `artifact_capture_failed` for every other local or receiver
outcome. Its detail is `accepted`, or `completion_unobserved` for a script or
module of a [service worker](native-network-v3.md#what-a-service-worker-answers)
that nothing says is whole. These event types use the `artifact` category in the normal event
stream, so a missing artifact is explicit evidence rather than silent loss.
A capture that ends (a stop, a deadline or a new configuration) names each
transfer the receiver has not yet answered with `artifact_capture_failed` and the
detail `capture_ended_before_acknowledgment`, while the session can still record
it. That record says the verdict had not arrived, not that the artifact is lost:
the receiver may still store it, and then the artifact store, not this record,
says it is there. The late verdict settles nothing a second time.
A rejection whose header was valid keeps the connection open, and the browser
reconnects after a connection failure. If it cannot reconnect, it emits one
`gap` record with the payload `artifact_channel_lost` in the `artifact`
category, or `vm` when only that category is enabled. Later artifacts are
refused at admission without a per-capture record.

The receiver has no size limit per artifact or per store. It refuses an
artifact only when storing it would leave less than its disk reserve free (4 GiB
by default), and the refusal is recorded. It streams and hashes content into
immutable content-addressed storage. Bodies, request targets, header blocks,
cookie lists and Canvas data URLs fail closed unless the session receiver is
started with sensitive capture enabled. See
`docs/architecture/artifact-transfer-channel.md` for the low-level design.

## VM finding payload

VM investigation evidence uses the `vm` category and `vm_finding` event type.
Its version-1 `VmFindingPayload` occupies the existing 128-byte inline payload,
so it adds no allocation, variable-length framing, or side channel to the
native event path. The fixed little-endian record is defined in
`include/reb/vm_finding.hpp`. The tracked Brave overlay mirrors that ABI in
`native_vm_finding.h`, with compile-time size, offset, and enum synchronization
checks in the native test suite.

Dynamic VM dispatch evidence uses `vm_dispatch_sample`, whose fixed 128-byte
payload is defined in `include/reb/vm_dispatch.hpp` and mirrored by
`common/native_vm_dispatch.h`. Runtime copies of `ArrayBuffer`, `Uint8Array`,
`Uint16Array`, and `Uint32Array` use artifact protocol version 1 with kind
`bytecode_buffer` and capture origin `runtime_typed_array`. The complete
stealth-session and ABI contract is in
[`VM Dynamic Debug v1`](../docs/product/vm-dynamic-debug-v1.md).

Each finding has stable finding, investigation, subject, and related-subject
identifiers. Its kind is one of interpreter, guest program, invocation, host
binding, hypothesis, or coverage. Host runtime and confidence are independent
fields because an observed WebAssembly boundary does not prove guest bytecode
semantics. Optional flags identify artifact ranges, partial evidence, dynamic
observations, and nested guest containers. Coverage findings carry bounded
observed and total counts; other finding kinds must leave those counters zero.

Labels are bounded printable ASCII metadata. The decoder rejects unknown enum
values, flags, nonzero reserved bytes, dirty label tails, invalid ranges, and
inconsistent coverage. Artifact bytes remain outside this record and are
referenced by the event header's `artifact_id` plus the optional range.

## Cold-path VM analysis document

Detailed deterministic VM analysis uses the version 1 JSON contract in
`vm-analysis-v1.schema.json`. The stored document is derived, content-addressed
evidence under `artifacts/analysis/vm-analysis-v1.json`; it never replaces the
immutable artifact bytes or the fixed-size timeline summary. Each result's
`frontend.dispatch_classification` follows
[VM dispatch classification v1](vm-dispatch-classification-v1.md): a structural
kind, selector source and repeat answer for every dispatch site, which decides
whether opcode claims may apply at all.

## VM opcode workspace

Inspector-free dynamic debugging writes the derived version 2 opcode workspace
defined by [`vm-opcode-workspace-v2.schema.json`](vm-opcode-workspace-v2.schema.json)
to `artifacts/analysis/vm-opcode-workspace-v2.json`. It is bound by digest to
the detector profile, VM analysis document, artifact manifest, and event store.
The backend and the `origin-trace-vm` CLI publish the analysis, this workspace
and the [host links](vm-host-links-v1.md) as one chain under a cooperative
writer lock (`vm-analysis-v1.json.reb-workspace-lock-v1`, waiting at most five
seconds for another writer). Dependants are removed before their source is
replaced and written after it, so after a crash or failed write each present
document still names the digest of the present one it was derived from; a
missing dependant is unavailable, not stale. If a previous dependant cannot be
removed, the earlier chain is kept on disk, the API still serves the new
analysis, and that dependant and its own dependants are reported unavailable.
A reader that opens these files
without that lock must still compare `analysis_digest` and
`workspace_document_digest` before joining them.
Integer switch cases and statically visible numeric handler tables are
`inferred`. A matching `vm_dispatch_sample` event upgrades that opcode to
`observed` for both JavaScript and Wasm artifacts. The separate
[caller report writer](vm-dispatch-input-v1.md) retains unverified reports without
that promotion or native host parentage. Absent native sampling remains the
named `sampler-unavailable` omission. A vm gap that names the interpreter and
carries a decimal drop count adds `dispatch-sample-budget` so a capped trace
stays incomplete. The owned register interpreter, the `javascript-switch-dispatch-v1` byte
program, and the `wasm-br-table-dispatch-v1` module can produce those samples
and that gap when their probe opt-in is enabled. Other JavaScript and Wasm
interpreters remain unsampled. Without a browser,
`reb-native-vm-fixture --emit-dispatch-events-v1` is the producer that proves
the consumer with real owned-fixture samples. The two page shapes are not part
of that CLI.

The `vm_dispatch_sample` v1 payload is the fixed 128-byte little-endian
`VmDispatchSamplePayload`. Validators require protocol version `1`, payload
size `128`, opcode at offset 8, zero reserved bytes, and nonzero finding and
investigation identifiers. The event envelope carries the interpreter artifact
ID. Runtime typed-array previews are SHA-256 verified and limited to 4096
bytes. Static initializers are never relabeled as runtime observations. See
[`vm-dynamic-debug-v1.md`](../docs/product/vm-dynamic-debug-v1.md) for the
analysis boundary.

The document names its producer, analyzer version, profile and profile digest,
input digests, limits, rule weights, per-rule observations, separate VM and
anti-bot scores, coverage omissions, residual unknowns, bytecode snapshots,
and evidence graph. Graph edges use only `observed`, `inferred`, `correlated`,
or `unknown`. Request projections add selection metadata but do not change the
stored document or claim exact value provenance.
The schema closes consumer-owned objects to additional properties, requires
canonical decimal identifiers and digest formats, and includes top-level input
coverage for bounded or malformed manifest and event records.

Protocol changes must remain backward-readable for stored research sessions.

## Request origin trace

The optional broker cold-path correlation index writes version 1 edge records
described by `origin-trace-edge-v1.schema.json`. Each edge connects two exact
event references and names one relationship: explicit parent, explicit request
initiator, request lifecycle, artifact/request correlation, a request issued
during a JavaScript invocation, or a settle record's invocation. Edge confidence
is only `observed` or `correlated`; the contract does not claim value causality.
The invocation relations come only from exact (session, process, invocation)
identities; see [native JavaScript invocation](native-js-invocation-v1.md#identity-and-relations).

The research UI projects a selected request into the bounded version 1 document
described by `origin-trace-document-v1.schema.json`. Missing predecessors,
cycles, ambiguous reused request IDs, and the 32-step traversal limit become
named gap records. Where the identity chain ends, `monotonic_time_ns`
proximity is a separate and weaker declared correlation input: at most one
cross-process record of the same request identity inside a bounded timestamp
window becomes a terminal `temporal_adjacency` step with `time_adjacent`
confidence, counted only in `time_adjacent_links`. It never replaces the
`no_predecessor` gap and never enters the coverage measure. Where identity ends
at the renderer's request record, an `invocation_value_flow` step is a
correlated link only when exactly one settled value's exact digested bytes
occur in a retained body of that request; two matches are the gap
`value_flow_ambiguous` and an over-bound search `value_flow_unsearched`. The optional `session_id` query selector scopes the request
before root selection; with the process/sequence pair it identifies one exact
event. Omitting it remains supported only for unambiguous retained matches.
Event and edge sidecars remain immutable inputs to this projection.

## Request signal profile

The optional broker cold-path signal index writes version 1 request summaries
described by `request-signal-profile-v1.schema.json`. It includes only counts,
categories, event references, and correlation context for Canvas, WebGL, Web
Audio, device and layout, Permissions, Storage, WebRTC, and Runtime evidence. It never records
API return values or request header, cookie, credential, or body content.

An explicit retained parent chain is `observed`. Earlier signal events in the
same session, process, navigation, and frame are only `correlated`. Profiles
carry a 32-event parent bound, deterministic retention state, and an optional
renderer initiator reference when the browser-process request inherits its
profile across the existing request-ID bridge.

## Local HTTP API

[`openapi.json`](openapi.json) describes the Origin Trace Rust backend HTTP
API for CLI clients. See [HTTP API usage and gaps](http-api.md) for endpoint
discovery, local request checks, and schema coverage.
Socket and native custom-scheme transports remain separate contracts.
[Evidence Package v1](evidence-package-v1.md) defines the metadata-only package
identity, inert supplied-document validator, and explicit guarded selected-store
export. Export and clear require cooperative immutable writer guards; legacy
unguarded stores remain available through existing read-only APIs.

## Request field provenance

Retired with CDP. The `FieldProvenance` extension on Runtime Hooks field-test
observations lived in the removed debugger actions, and its schema left
[`openapi.json`](openapi.json) with them. The
[feature design](../docs/product/request-field-provenance-v1.md) remains a
historical record.

[Float32 Comparison v1](float32-comparison-v1.md) defines explicit binary32
inputs of any size, exact bits, finite metrics and completeness policies.

[Supplied Evidence Comparison v1](evidence-comparison-v1.md) defines the read-only
comparison of two strictly validated metadata packages, exact scoped references,
cross-session ambiguities, unknown observer comparability, deterministic bounded
pages and the local HTTP/CLI contract.

- [Investigation notebook v1](investigation-notebook-v1.md): bounded local research notes and exact retained evidence pins in the existing Analyst library.

[Native WebSocket records v1](native-websocket-v1.md) records WebSocket connections, handshakes and whole messages in the browser: event types 55 to 58, artifact kind 15 with capture origin 21, the message log, and the exclusions for kinds of connection that are not recorded. [WebSocket capture v1](websocket-capture-v1.md) (retired with CDP) specified bounded CDP message identities, raw payload encoding, loss counters and Traffic inspection.

- [VM execution semantics v1](vm-semantics-v1.md): bounded supplied traces, exact step provenance, declarative hypotheses and differential validation; capture-backend-neutral, no automatic code execution.

## Scoped local response overrides

[Local overrides v1](local-overrides-v1.md) documents the historical exact URL,
method, target, experiment, digest and expiry format. Offline preparation remains;
live fulfillment and CLI arming/disarming were removed with CDP.

[Native compiled scripts](native-compiled-scripts-v3.md) adds artifact capture
origin 14, `compiled_script`, valid only for JavaScript with a nonzero execution
context, and retires Blink's code generation hook as the producer of origin 2.

Runtime allocating-script provenance adds artifact capture origin 8,
`runtime_allocating_script`, valid only for JavaScript with a nonzero execution
context. The fixed 128-byte artifact ABI remains version 1. A runtime buffer's
`parent_artifact_id` is assigned from the browser's exact native script registry,
scoped by renderer, execution context and frame in the active session. Source
URLs never determine this identity. `creator_event_id` names the admitted native
snapshot observation when available, otherwise zero. The manifest preserves both
IDs. Missing source, source URL and registry capacity are visible capture failures.

[VM opcode workspace v2](vm-opcode-workspace-v2.md) preserves owned dispatch
sample identities, guest positions and explicit units, source artifact digests,
and separate bounded effect/coverage/traversal declarations. Historical v1
workspaces are rejected rather than silently upconverted.

- [Owned opcode experiments v1](owned-opcode-experiments-v1.md): explicit, input-specific native confirmation and counterexamples.

## Native-only capture

Executable CDP APIs/transport have been removed. Legacy schemas may describe
historical saved records, not supported runtime operations. Retired contracts
kept as historical records: [API observation catalog v1](api-observation-catalog-v1.md),
[Element screenshot v1](element-screenshot-v1.md),
[Live Wasm inspection v1](live-wasm-inspection-v1.md)
(successor for attached-instance commands: [live Wasm instance commands v1](live-wasm-instance-v1.md)),
[Paused import-object map v1](paused-import-object-v1.md) and
[WebSocket capture v1](websocket-capture-v1.md).
[Native Wasm dispatch observations](native-wasm-dispatch-v1.md) use a separate
typed128-byte payload and exact artifact/site validation; they are not legacy
guest-PC samples.

[Native JavaScript dispatch observations](native-js-dispatch-v1.md) are the
JavaScript counterpart: a typed 128-byte payload naming an armed static site
by script text key and UTF-16 anchor, with activation and parent activation.

The [native recording stream](native-recording-stream-v1.md) is the one ordered,
lossless record of what a page thread executed in a complete recording session:
every branch, call, script, module and event. Its V8 writer exists, and
JavaScript control flow records into it (V8 patch `0029`). Kinds `0x30` to
`0x3d` of that stream hold the *outside inputs*: every value and call that
crosses between the page's code and the browser or the machine, so a recording
can be replayed from the stream alone (V8 patch `0031`). A light recording
holds those alone, in a stream of version 2 (V8 patch `0038`). The
[recorder service](../services/recorder/README.md) and the verifier that carry
and check its files exist; no renderer installs a sink yet.

### Native VM event types

The numeric type is defined once per language: `reb::EventType` in
`include/reb/event.hpp` and `reb::NativeProbeType` in the overlay's
`common/native_probe_event.h`, kept equal by static assertions. JSON readers
use the names. Type 53 is written only by the broker, so it has no overlay
counterpart.

| Type | Name | Payload | Contract |
| --- | --- | --- | --- |
| 16 | `vm_dispatch_sample` | `include/reb/vm_dispatch.hpp` | [VM Dynamic Debug v1](../docs/product/vm-dynamic-debug-v1.md) |
| 17 | `wasm_dispatch_observation` | `include/reb/wasm_dispatch.hpp` | [native Wasm dispatch](native-wasm-dispatch-v1.md) |
| 18 | `wasm_guest_dispatch` | `include/reb/wasm_guest.hpp` | [native Wasm guest](native-wasm-guest-v1.md) |
| 19 | `wasm_guest_invocation` | `include/reb/wasm_guest.hpp` | [native Wasm guest](native-wasm-guest-v1.md) |
| 20 | `wasm_indirect_observation` | `include/reb/wasm_dispatch.hpp` | [native Wasm call_indirect](native-wasm-dispatch-v1.md#call_indirect-observations) |
| 21 | `js_dispatch_observation` | `include/reb/js_dispatch.hpp` | [native JavaScript dispatch](native-js-dispatch-v1.md) |
| 24 | `js_invocation_start` | `include/reb/js_invocation.hpp` | [native JavaScript invocation](native-js-invocation-v1.md) |
| 25 | `js_invocation_settle` | `include/reb/js_invocation.hpp` | [native JavaScript invocation](native-js-invocation-v1.md) |
| 26 | `js_invocation_request` | `include/reb/js_invocation.hpp` | [native JavaScript invocation](native-js-invocation-v1.md) |
| 27 | `wasm_execution_outcome` | `include/reb/wasm_dispatch.hpp` | [native Wasm execution outcomes](native-wasm-dispatch-v1.md#execution-outcomes) |
| 28 | `wasm_dispatch_overflow` | `include/reb/wasm_dispatch.hpp` | [native Wasm overflow identities](native-wasm-dispatch-v1.md#overflow-identities) |
| 29 | `wasm_indirect_overflow` | `include/reb/wasm_dispatch.hpp` | [native Wasm overflow identities](native-wasm-dispatch-v1.md#overflow-identities) |
| 30 | `request_headers` | `include/reb/network_headers.hpp` | [native network v3](native-network-v3.md#records) |
| 31 | `response_headers` | `include/reb/network_headers.hpp` | [native network v3](native-network-v3.md#records) |
| 32 | `cookie_list` | `include/reb/network_cookies.hpp` | [native network v3](native-network-v3.md#network-cookie-lists) |
| 33 | `response_body` | `include/reb/network_response_body.hpp` | [native network v3](native-network-v3.md#response_body-type-33) |
| 34 | `request_initiator_stack` | `include/reb/request_stack.hpp` | [native network v3](native-network-v3.md#request-initiator-stacks) |
| 35 | `script_identity` | `include/reb/request_stack.hpp` | [native network v3](native-network-v3.md#script_identity-type-35) |
| 36 | `capture_exclusion` | `include/reb/network_scope.hpp` | [native network v3](native-network-v3.md#capture_exclusion-type-36) |
| 37 | `tab_set` | `include/reb/tab_link.hpp` | [native network v3](native-network-v3.md#tab_set-type-37) |
| 38 | `request_tab_link` | `include/reb/tab_link.hpp` | [native network v3](native-network-v3.md#request_tab_link-type-38) |
| 39 | `script_cookie` | `include/reb/network_cookies.hpp` | [native network v3](native-network-v3.md#script-cookie-access) |
| 40 | `request_watch_match` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 41 | `listener_dispatch` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 42 | `timer_observation` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 43 | `csp_violation` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 44 | `exception_observation` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 45 | `dom_mutation` | `include/reb/debugger_observation.hpp` | [native debugger observation v1](native-debugger-observation-v1.md) |
| 46 | `navigation_initiator_stack` | `include/reb/request_stack.hpp` | [native network v3](native-network-v3.md#navigation_initiator_stack-type-46) |
| 47 | `navigation_initiator_link` | `include/reb/request_stack.hpp` | [native network v3](native-network-v3.md#navigation_initiator_link-type-47) |
| 48 | `async_task_stack` | `include/reb/request_stack.hpp` | [native network v3](native-network-v3.md#async_task_stack-type-48) |
| 50 | `request_extension_link` | `include/reb/tab_link.hpp` | [native network v3](native-network-v3.md#request_extension_link-type-50) |
| 51 | `script_compiled` | `include/reb/compiled_script.hpp` | [native compiled scripts](native-compiled-scripts-v3.md) |
| 52 | `memory_cache_reuse` | `include/reb/network_scope.hpp` | [native network v3](native-network-v3.md#memory_cache_reuse-type-52) |
| 53 | `broker_refusal` | `include/reb/broker_refusal.hpp` | [broker refusal v1](broker-refusal-v1.md) |
| 54 | `capture_stream_end` | `include/reb/capture_stream_end.hpp` | [capture completeness v1](capture-completeness-v1.md#the-browsers-end-record-capture_stream_end-type-54) |
| 55 | `websocket_recorder` | `include/reb/websocket.hpp` | [native WebSocket records](native-websocket-v1.md#websocket_recorder-type-55) |
| 56 | `websocket_opened` | `include/reb/websocket.hpp` | [native WebSocket records](native-websocket-v1.md#websocket_opened-type-56) |
| 57 | `websocket_messages` | `include/reb/websocket.hpp` | [native WebSocket records](native-websocket-v1.md#websocket_messages-type-57) |
| 58 | `websocket_closed` | `include/reb/websocket.hpp` | [native WebSocket records](native-websocket-v1.md#websocket_closed-type-58) |
| 66 | `debugger_attached` | `include/reb/debugger_pause.hpp` | [native debugger pause v1](native-debugger-pause-v1.md) |
| 67 | `debugger_paused` | `include/reb/debugger_pause.hpp` | [native debugger pause v1](native-debugger-pause-v1.md) |
| 68 | `debugger_resumed` | `include/reb/debugger_pause.hpp` | [native debugger pause v1](native-debugger-pause-v1.md) |
| 69 | `debugger_breakpoint` | `include/reb/debugger_pause.hpp` | [native debugger pause v1](native-debugger-pause-v1.md) |

`wasm_indirect_observation` payloads are version 2 and `wasm_guest_invocation`
version 4: each adds the JavaScript invocation context in previously reserved
bytes, and older versions remain readable as not observed.
`wasm_dispatch_observation` payload version 3 adds the direct-call caller in
the next reserved bytes. Versions 1 and 2 stay readable as a caller that was
not observed, which is distinct from an unknown host caller. See
[invocation context of Wasm records](native-js-invocation-v1.md#invocation-context-of-wasm-records).
`get_events` and `wait_for_events` return the two Wasm observation payloads
decoded as `wasm_observation` beside the hex, and the overflow payloads
decoded as `wasm_overflow`. See
[event queries](native-wasm-dispatch-v1.md#event-queries). The three
JavaScript invocation records get `js_invocation` the same way; see
[invocation event queries](native-js-invocation-v1.md#event-queries).
`wasm_dispatch_overflow` and `wasm_indirect_overflow` are version 1 and do not
carry invocation or caller context: they are compact identities for samples a
budget refused, not full observations.
