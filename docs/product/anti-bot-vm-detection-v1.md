# Anti-Bot VM Detection v1

## Status

This document is the authoritative product and architecture specification for
the first virtual-machine detection milestone. It records the decisions made
during the design interview and defines the boundary between this milestone,
later opcode reconstruction, and later exact value tracing. Dynamic, inspector-free
observation and the opcode workspace are specified in
[`vm-dynamic-debug-v1.md`](./vm-dynamic-debug-v1.md).
Authorization and capture boundaries for research sessions are defined in
[`SAFETY.md`](../../SAFETY.md).

## Retained runtime evidence implementation

The local analyzer currently links retained Canvas/WebGL, Navigator/device, and
Web Audio operations to artifact findings. Web Audio uses only existing
`web_audio` / `api_call` metadata; there is no new capture or static audio keyword
rule. Each runtime family contributes at most 25 relevance points per artifact,
independent of the structural VM score and tier. Ordinary audio use is not proof
of fingerprinting, anti-bot behavior, a vendor, or a virtual machine.

Runtime observations name their exact `(session_id, process_id,
sequence_number)` event, rather than a fabricated source-byte coordinate. Graph
IDs include all three fields. The legacy `event_sequence` field remains for
existing consumers. Explicit matching nonzero artifact IDs support `observed`
attribution. Otherwise a matching session, navigation metadata, and nonzero
frame support only `correlated` evidence. A later explicitly attributed event is
preferred to an earlier correlated representative without increasing the score.

Zero frame IDs never establish shared context. When both frame IDs are zero,
only an explicit nonzero artifact match can identify a browser signal; otherwise
coverage reports `runtime-frame-attribution-unavailable`. Native operation
probes currently do not provide script artifact IDs, runtime stacks, or navigation
identity. Their audio observations therefore usually support frame correlation,
not observed script attribution. A matching zero navigation ID only means both
records lack navigation identity. Worker and detached-frame activity can remain
unattributed. Neither signal nor request edges establish causal ordering or
exact value flow.

Missing, zero, noncanonical, or out-of-range event identity fields and missing or
unsupported envelope versions (other than 2 or 3) produce an input omission. Identical duplicate events are coalesced; conflicting records
with the same identity are both excluded and reported. Native transport `gap`
markers deliberately repeat the preceding event identity, so they are handled
separately and never invalidate retained signals. A `capture-gap` omission counts
markers only, not lost events; overlapping queue/sequence losses are not summed.
The analysis reads the whole artifact manifest and event store, streamed up to
the length each had when the read began, and keeps only the records it uses.
Frame correlation is a count, not a copied list: every artifact of a frame
shares its request and browser-signal records, so producer `1.11.0` folds them
once into per-frame counts. The graph keeps one scoring representative per
rule, the attributed record if there is one; `runtime_context` counts the
frame's request records and each rule's observed and correlated records, and
names the `get_events` parameters (`events_filter`) that list them. Producers
before `1.11.0` copied up to 1,024 records into each artifact's graph and
`related_request_ids`, and read only the newest 10,000 manifest and 100,000
event records. Input omissions are counted per reason with the first line each
was seen on. A session reloads the same scripts in navigation after
navigation, so the pass reads, verifies and analyzes each content (kind,
SHA-256, content path and size) once and names the result for every artifact
that shares it. An artifact with an opcode workspace is analyzed on its own,
because the workspace joins that artifact's samples under its own work meter.
The pass keeps the 1,024 most recent contents for reuse; an older one is
analyzed again if it reappears. Each result is spooled in canonical form to an
unnamed private file in the artifact store as it is produced. Memory then holds
the document's other fields, a byte range per result, and the indexes of
findings and exact request links. The document is digested, published and
served as a stream. VM Lab reads the `view=findings` projection, which lists
failures and candidate or likely-vm tiers and counts the rest. It is streamed
from the spool too, because every failure is listed, and VM Lab counts the
failures by error code in its notice.

Runtime evidence profile version `2`, introduced in producer `1.1.0`, binds the
relevance weights and identity semantics. The HTTP analysis cache tracks changes to both
the artifact manifest and event store, including event-only appends, replacement,
and clearing. On Unix the cache key includes file identity, change time, and a
content hash, so a same-size replacement or rewrite with a restored modification
time cannot reuse stale analysis when the filesystem does not advance change time.
The hash is read again whenever identity, size or either time moves, and is
reused only once its read began 3 seconds after the file's change time, longer
than any supported filesystem's change-time tick, so a long session is not
rehashed on every request.
A symlink is identified as a link and is not hashed through. Other platforms
recompute before deciding whether to return 304. The same bounded analyzer powers the HTTP API and offline CLI.
This increment does not implement the broader stack, semantic VM, or exact value
tracing promises below.

## Release promise

Given an authorized Deep Analysis capture, Origin Trace automatically scans
captured JavaScript and WebAssembly artifacts, identifies bytecode and virtual
machine candidates with deterministic evidence, and ranks the candidates most
likely to participate in anti-bot behavior.

The researcher can also start from a selected request or request field and see
the VM, bytecode, browser-signal, stack, artifact, and request evidence that is
observed, inferred, correlated, or still unknown.

Version 1 is a detection milestone. It does not promise recovered opcode
semantics, complete guest disassembly, or exact value provenance through every
transformation.

## Decisions

### Product outcome

- Detection is the first release gate.
- Reconstruction and exact value tracing remain later milestones.
- Detection covers pure JavaScript VMs, pure WebAssembly VMs, and mixed VMs
  whose interpreter, bytecode production, or host bindings cross the two
  runtimes.
- The generic VM detector remains useful outside anti-bot research. A separate
  anti-bot analysis pack ranks generic VM evidence by its relationship to
  fingerprinting, environment checks, automation checks, timing, entropy,
  encoding, cryptography, sensor aggregation, and outgoing telemetry.

### Two-tier findings

The analyzer exposes broad low-confidence candidates without promoting them to
confirmed VM findings. A `likely-vm` hypothesis requires multiple independent
evidence families.

The two result tiers are:

1. `candidate`: one or more relevant structures were observed, but evidence is
   insufficient to claim a VM.
2. `likely-vm`: the configured deterministic threshold and required independent
   evidence families were satisfied.

No finding uses the word `confirmed`. Confirmation requires a later isolated
experiment that observes bounded dispatch and state movement.

### User workflows

Version 1 has two primary entry points:

1. Automatic scan after artifacts arrive during an authorized Deep Analysis
   session.
2. Request-first analysis from a selected anti-bot request or field, ranking
   related artifacts and VM candidates without claiming exact value flow.

Artifact-first navigation remains available as a supporting workflow.

### Two-stage analysis

Every captured JavaScript and WebAssembly artifact receives cheap, bounded
triage. Deep semantic analysis runs only for candidates selected by one or more
of these conditions:

- triage score reaches the configured candidate threshold;
- the artifact is linked to a selected request;
- the artifact creates or consumes runtime-generated code or candidate
  bytecode;
- a researcher explicitly requests deeper analysis.

Triage and deep-analysis limits are versioned analyzer-profile inputs. Reaching
a limit produces partial coverage with named omissions. It never produces a
complete result from a bounded prefix.

### Capture coverage

Detection covers both network-loaded and runtime-generated artifacts. Deep
Analysis must preserve creator provenance for:

- external, inline, module, worker, service-worker, blob, data URL, and dynamic
  import JavaScript;
- `eval` and `Function` constructor source;
- network-loaded WebAssembly;
- WebAssembly compiled or instantiated from runtime bytes;
- decoded or decrypted candidate bytecode buffers when a bounded observation
  point is available.

Unsupported creation paths, exhausted queues, and unavailable bytes remain
visible coverage gaps. Page JavaScript is not the authoritative capture layer.

### Deep Analysis authority

Complete runtime-generated source and byte capture is available only in a
visibly enabled Deep Analysis session. Authorization is scoped by origin,
frame, category, sensitivity, duration, artifact count, per-artifact bytes, and
total bytes.

Inactive probes remain allocation-free. Active probes never block the renderer
on analysis, storage, UI, or socket delivery. Every queue has explicit drop and
sequence-gap evidence.

### Candidate bytecode

When observable within the session limits, the system preserves a bounded
snapshot of candidate guest bytecode together with its producer, consumer,
artifact, source range or runtime buffer identity, digest, and truncation
status.

When bytes cannot be captured safely, the finding retains the candidate
location and an explicit unavailable reason. Continuous guest-instruction
tracing is outside version 1.

### Fingerprint evidence graph

The internal representation is a graph because values and control can cross
shared functions, promises, tasks, frames, workers, and JavaScript/WebAssembly
boundaries. The UI may project a selected acyclic portion as a tree.

Version 1 links Canvas, WebGL, Navigator, screen, locale, timezone, hardware,
platform, and automation-indicator evidence to responsible artifacts and VM
candidates, then continues toward likely anti-bot requests using
evidence-labeled correlation.

Every edge has exactly one epistemic state:

- `observed`: a native API boundary, runtime stack frame, artifact creation,
  JavaScript/WebAssembly boundary, or request event was captured;
- `inferred`: bounded static analysis identified a relationship;
- `correlated`: frame, task, artifact, initiator, request, or bounded timing
  evidence supports a relationship without proving causality;
- `unknown`: required evidence was unavailable, ambiguous, or outside coverage.

Version 1 does not relabel correlation as exact value provenance.

### Runtime stacks and adaptive exploration

Deep Analysis initially captures bounded, deduplicated runtime stacks. Unique
stacks are stored once and referenced by identifier. Each capture states its
maximum depth, truncation status, sample policy, and dropped count.

When a high-value fingerprint event remains ambiguous, the analyzer may
automatically request a deeper stack within the already authorized Deep
Analysis session. Escalation is restricted to a named API, frame, artifact, or
VM candidate, with independent time, event-count, depth, and byte limits. It
cannot silently become site-wide unlimited stack capture.

If the event will not recur, the UI may offer an explicit scoped reload. A
failed or incomplete exploration remains visible.

### Deterministic scoring

Version 1 uses versioned deterministic rules. Machine learning does not decide
finding tiers. Agent interpretation may explain or prioritize evidence but
cannot change the stored score or promote a finding.

Every score contains its contributing rule identifiers, weights, evidence
references, evidence-family coverage, threshold, and analyzer profile. Exact
weights are fixture-driven and versioned rather than treated as universal
truth.

The current JavaScript implementation scores bounded, approximately delimited
function regions using regular-expression rules over a same-length mask. Block
and line comments, single- and double-quoted strings, and raw template text do
not contribute generic VM observations. Masking preserves original UTF-8 byte
coordinates; artifact bytes and the original-source input to literal bytecode
extraction are unchanged. The separate static anti-bot relevance heuristics
continue to inspect the original source.

This mask is not a complete JavaScript lexer or AST analysis: it masks entire
templates, including executable interpolations, and does not model regular
expression literals. Structural parsing, syntax/binding validation, and
multiple candidate-region output remain later work. These limits prevent any
claim of complete executable-code recognition or semantic VM detection.

Producer `1.1.1` emits `profile.javascript_scoring_version: 2` for the masked
scoring correction. This field changes the profile and document digests (and
therefore the HTTP ETag), including when unchanged executable evidence produces
the same score. The v1 contracts accept earlier documents without the field;
the `profile_id` remains `anti-bot-vm-detection-v1`.

Producer `1.9.0` emits `profile.javascript_scoring_version: 3`. A loop that
calls a temporary holding an indexed read (`const h = ops[op]; h(s)`) is
also a dispatch loop, so such an interpreter is no longer scored as if it had
no dispatch. So is a threaded cycle: a table literal whose own functions
dispatch the table again, directly or through a named function of the region
(`ops = [function (s) { return ops[code[pc++]](s); }]`), which repeats without
a syntactic loop. A region whose table re-enters itself this way can
therefore rise from `candidate` to `likely-vm` when recovery finds handlers.
Version 2 documents remain valid.

Producer `1.12.0` analyzes an artifact of any size. It reads every byte,
scores every function region and counts every rule match, so
`matches_truncated` is always false. A Wasm module is no longer refused for
its section, function or instruction count. The scan stays linear: each
region is scored over its own text, with nested regions collapsed, and the
calls a threaded cycle needs are collected once per region and merged into
its parent. The removed `max_artifact_bytes`, `max_js_*` and `max_wasm_*`
limits are absent from its profile, so its profile digest differs; earlier
documents that carry them remain valid.

Producer `1.13.0` lists every site of an artifact's dispatch classification,
in byte order, and every decoded site of a Wasm module's dispatch inventory,
ranked. Earlier producers listed the 256 strongest or best ranked and counted
the rest in `omitted_site_count`, which a Wasm inventory also reported as a
`dispatch-inventory-limit` coverage omission. `omitted_site_count` is now
always 0, no such omission is added, and the profile digest is unchanged.

Producer `1.14.0` expands element tables of any size, so a table past
1,000,000 placed slots or a threaded chain past 1024 handlers is classified
rather than counted as a `classification-trace-limit` unknown. The profile
digest is unchanged.

Producer `1.15.0` adds the classification's `indirect_tables`: each table and
call type a `call_indirect` site uses, listed once with every matching slot.
A site still lists the first 32 of those slots, so the document grows with sites
plus slots rather than sites times slots. The profile digest is unchanged.

Producer `1.16.0` gives aliased calls and if ladders an `anchor_offset`, and
self calls `location.read_anchor_offsets`, where the native JavaScript dispatch
probe can observe them. Every form that writes a variable now counts as a write
of it, wherever it is declared, so a call whose handler has another source is no
longer tied to a table it only sometimes reads; such a site loses the handler
table role and may stop being an interpreter candidate. Other roles, the scoring
rules and the profile digest are unchanged.

The generic JavaScript signal families include:

- a persistent loop with switch, function-array, object-map, or indirect
  dispatch;
- instruction-pointer reads, writes, and advancement;
- indexed reads from a candidate bytecode source;
- stack, register, memory, or shared-state effects;
- handler functions or generated handler candidates;
- bounded exits and unknown dispatch frontiers.

The generic WebAssembly signal families include:

- a dispatch loop containing `br_table`, `call_indirect`, or table-based
  selection;
- locals or globals behaving like an instruction pointer;
- repeated linear-memory loads and stores around dispatch;
- tables or function indices behaving like handlers;
- data segments or runtime buffers read as bytecode;
- bounded exits and unknown dispatch frontiers.

Anti-bot relevance is a separate score derived from observed or correlated
fingerprint API access, environment and automation checks, encoding and
cryptography candidates, sensor aggregation, and request relationships. Vendor
names, URLs, or hashes may add relevance but can never establish `likely-vm`.

### Analysis packs

The generic detector owns normalized evidence and scoring semantics. Optional,
versioned target-specific analysis packs may add selectors, relationships,
labels, and weights above that contract.

A pack cannot discard generic residual unknowns, weaken capture authorization,
or turn a vendor signature into proof. Unknown or changed versions fall back to
generic analysis.

## Shared analysis model

JavaScript and WebAssembly frontends produce the same runtime-neutral model:

- interpreter candidate;
- dispatcher and exit;
- guest-program or candidate-bytecode source;
- instruction pointer;
- stack, register set, and memory region;
- opcode or handler candidate;
- invocation;
- host binding;
- hypothesis;
- coverage and residual unknown.

Frontend-specific coordinates remain attached to every observation:

- JavaScript uses artifact identity, exact byte and source ranges, callable
  identity, and AST observation identity.
- WebAssembly uses artifact identity, section, function index, byte offset,
  instruction offset, and optional data or memory range.
- Mixed evidence links the original frontend observations and uses
  `host_runtime=mixed`; it never erases the boundary.

The existing fixed-size `VmFindingPayload` remains a bounded timeline summary.
Detailed rules, graph nodes, edges, stacks, bytecode snapshots, analysis
profiles, and residual unknowns belong in a versioned cold-path analysis
document keyed by session, investigation, artifact digest, and analyzer-profile
digest.

## REA integration boundary

[REA](https://github.com/morluto/rea/tree/472b72a53068a8e2ec78fe239d687023482daaa7)
is an architectural reference at reviewed revision
`472b72a53068a8e2ec78fe239d687023482daaa7`. Its source provides evidence identity,
coverage, and explicit effect contracts. This is source inspection, not a claim
that upstream tests or all REA capabilities were validated here.

The current detector is the Rust implementation in
[`vm.rs`](../../apps/origin-trace-backend/src/vm.rs), not a REA CLI adapter. It
uses name-dependent masked lexical JavaScript rules, decoded WASM opcode and
section clues, and retained runtime relevance. AST/binding-linked VM candidates
and guest semantics remain later work. The [analysis catalog](./analysis-catalog-v1.md)
exposes the actual profile, rule IDs, reviewed sources, and limitations. REA is
not part of Brave capture or the renderer hot path. MCP remains out of scope.

## Processing pipeline

```text
native capture and immutable artifacts
  -> bounded artifact triage
  -> JavaScript frontend or WebAssembly frontend
  -> runtime-neutral VM evidence model
  -> generic deterministic VM scoring
  -> anti-bot relevance pack
  -> fingerprint and request evidence graph
  -> cold-path analysis store and summary VM events
  -> Origin Trace automatic and request-first views
```

Analysis failures never modify captured evidence. Results are content-addressed
derived records that name their producer, version, profile, inputs, limits,
coverage, and transformation history.

## User interface

Automatic scan presents ranked candidates with separate VM confidence and
anti-bot relevance. Each result shows runtime, tier, score, contributing
signals, coverage, source location, related browser signals, related requests,
and residual unknowns.

Request-first analysis starts from a selected request or field and shows a
tree projection containing only evidence relevant to that selection. Edge
styling and accessible text expose observed, inferred, correlated, and unknown
states. The researcher can pivot from every node to its immutable artifact,
source range, WASM offset, runtime stack, bytecode preview, event, or request.

The UI includes loading, empty, disconnected, malformed-analysis,
partial-coverage, sequence-gap, unavailable-artifact, and exploration-failed
states. Search and filtering never mutate stored evidence.

## Validation corpus

Repository CI requires source-owned deterministic fixtures for:

1. pure JavaScript, pure WebAssembly, and mixed VM positives;
2. minified, packed, and obfuscated non-VM negatives;
3. fingerprinting and anti-bot-like code without virtualization;
4. malformed, truncated, oversized, cyclic, deeply nested, and unsupported
   artifacts;
5. scoring thresholds, stable reruns, named limits, omissions, residual
   unknowns, and false-positive regression cases.

## Version 1 acceptance gates

Version 1 is complete only when:

1. Automatic analysis detects the source-owned JavaScript, WebAssembly, and
   mixed VM fixtures and does not promote negative fixtures.
2. Network-loaded and runtime-generated artifacts preserve creator provenance,
   limits, drops, and unavailable reasons through the intended capture path.
3. Candidate bytecode snapshots are bounded, content-addressed, and linked to
   their producers and consumers when observable.
4. Canvas/WebGL and Navigator/device events attribute to runtime stacks,
   artifacts, and VM candidates; selected requests show evidence-labeled
   correlation without claiming exact causality.
5. Deterministic scores are reproducible, decomposable, profile-bound, and
   covered by threshold and false-positive tests.
6. The full required repository validation passes, including native,
   end-to-end, sanitizer, Python compilation, application packaging, code-sign
   verification, and available Brave integration checks.

If a required platform or Brave toolchain is unavailable, the exact gap is
reported and the corresponding acceptance gate remains unclaimed.

### Handler recovery classification revision

Detector producer `1.3.0` adds the profile flag
`javascript_likely_vm_requires_handlers: true`. JavaScript structural scoring
still uses scoring version 2, but a likely-ranked pattern without a recovered
static handler table remains a partial candidate. The flag changes the profile
digest so catalogs do not describe historical results as using this policy.
Wasm classification is unchanged. Historical v1 profiles without the flag remain
schema-valid; missing metadata does not imply that handler recovery was required.

### Dispatch structure classification revision

Detector producer `1.6.0` records
[`vm-dispatch-classification-v1`](../../protocol/vm-dispatch-classification-v1.md)
for every analyzed artifact. Each JavaScript and Wasm dispatch site gets a
structural `dispatch_kind`, `selector_source` and `repeats`, and a role derived
from them. An interpreter is a cursor-like selector re-derived in a loop. A
dispatch that fires once on a call argument is a multiplexer: its constants
route one call and are not opcodes. A large `br_table` outside a
selector-advancing loop, such as a compiled `match`, is not an interpreter.
Scoring, tiers and the profile digest are unchanged; the record is
interpretation and never changes a tier. Opcode workspace producer `2.9.0`
claims guest opcodes only from a switch or handler table tied to an
interpreter-candidate site; handlers that recovery finds elsewhere are
reported as `handler-withheld`, and the tier stays as recovery alone decides. The same revision
places Wasm element segments at their evaluated offsets, so element-table
slots and `call_indirect` fanout use real table indexes.
