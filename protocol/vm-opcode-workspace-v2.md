# VM opcode workspace v2

The [schema](vm-opcode-workspace-v2.schema.json) owns the derived document at
`ARTIFACT_STORE/analysis/vm-opcode-workspace-v2.json` and the existing
`GET /api/analysis/vm/opcodes` response. The UI rejects v1 instead of guessing
missing identities, units, effects or coverage. Historical v1 files are not
rewritten. The source analysis remains a separately digested document.

## Scope and identity

Each workspace preserves its interpreter artifact ID, full source artifact
SHA-256, finding ID, runtime, and capture mode. Unknown capture mode remains
`unknown`; an absent provenance sidecar has a null input digest. Document hashes
use the existing sorted-key, ASCII-escaped canonical JSON with the
`document_digest` member excluded. Hashes identify content, not authenticity,
authorization or correctness of a researcher's artifact binding.

Each retained dispatch sample has the original event identity
`{session_id,process_id,sequence_number}`, PC, opcode, selected handler index,
sample index, operand count, finding/investigation IDs and interpreter/bytecode
artifact IDs. uint64 IDs remain canonical decimal strings. PC/opcode/index
fields preserve the existing uint32 payload exactly. Host payloads are not
copied into this document. No instruction bytes or operand values are inferred
from these numbers.

Admission requires the full version-1 128-byte dispatch payload, clean reserved
bytes, nonzero finding/investigation/interpreter IDs, exact payload interpreter
identity, and matching event artifact/session/navigation/frame. Truncated
payloads and conflicting event identities are rejected. Repeated identical
records are deduplicated by the existing input reader. Matching an opcode alone
never establishes interpreter identity.

`sample_count` counts all accepted samples for the workspace, including opcodes
without static handlers. JavaScript and Wasm workspaces both admit a
`vm_dispatch_sample` whose interpreter artifact id is that workspace's
artifact. `samples` retains the first 4096 in input order; further
accepted samples still count and add `sample-limit`. Handler counts include only
the accepted samples of that opcode; document counts sum workspace counts.
Unmatched opcodes stay in samples and residual unknowns. No accepted samples
and no dispatch-budget loss produces `sampler-unavailable`, preserving static
handler candidates.

Native Wasm workspaces keep three separate streams. `sample_count` covers only
the `samples` records above. `native_wasm_observation_count` counts physical
`br_table` executions and `native_guest_sample_count` counts adapter-interpreted
guest samples, with matching per-handler `native_wasm_sample_count` and
`native_guest_sample_count`. V8 emits both a physical observation and a guest
sample for one execution at an adapter dispatch site, so the two native counts
overlap and are never added together or into `sample_count`. A consumer that
needs a lower bound on distinct executions at one handler uses the largest of
the three counts. Producers before 2.7.0 summed all three into `sample_count`;
consumers read those documents with that older arithmetic.

Producer 2.14.0 adds a fourth native stream to every Wasm workspace.
`native_wasm_indirect_observations` keeps at most 4096 accepted
`wasm_indirect_observation` rows and `native_wasm_indirect_observation_count`
counts every accepted one; `native-wasm-indirect-observation-limit` names the
rest and `native-wasm-indirect-observation-invalid` counts rejected records.
A row names the exact `call_indirect` or `return_call_indirect` instruction
(function, module byte offset and its table immediate), the dynamic `slot`, the
`resolution` of the table entry the call was about to use (`resolved`, `null`,
`out-of-bounds`, `foreign` or `unresolved`) and, only when resolved, the callee
function index in this module. A slot is not a guest opcode. These rows never
change a handler row or `sample_count`. See
[native Wasm dispatch](native-wasm-dispatch-v1.md#call_indirect-observations).

A module byte offset in `native_wasm_observations`,
`native_wasm_indirect_observations`, `native_guest_samples` (and their
`host_import_call_offsets`) and `nested_guests` is at least 8 and below 1 GiB,
V8's largest module; function and table indexes stay below 16 Mi. The schema
capped those offsets at 16 Mi after the producers, decoders and the UI had
moved to 1 GiB, so the backend's own schema check refused a document with a
site past 16 MiB. The contract version stays 2: the bound now matches what
every producer writes, and no document that validated before changes meaning.

Each `native_wasm_observations` and `native_guest_samples` row carries
`monotonic_time_ns`, the accepted native event's monotonic time as a canonical
unsigned decimal string, like the other 64-bit identifiers. A consumer can show
when a retained row happened after its event has left the bounded event window.
The field is optional: producers before 2.8.0 omit it, and their documents stay
valid.

A `vm` `gap` whose artifact id is the interpreter and whose payload is a
decimal count is a dispatch-budget loss. The workspace adds
`dispatch-sample-budget` with that summed count and keeps coverage incomplete.
`sampler-unavailable` stays reserved for a workspace that retained no samples
and has no such loss. The 16-sample cap is one gap weight, not one gap per
dropped step. The renderer writes the count before its next record of any kind,
and otherwise before the queue of a capture that is stopped by hand closes,
before the time limit and before the browser ends the page's process. Dispatch sampling therefore ends 250 ms before that limit,
like paced Wasm sampling
([the last counts](native-stream-end-v1.md#the-last-counts)).

## Native browser capability boundary

The `vm_finding` and `vm_dispatch_sample` ABIs, a caller-fed bounded writer,
and an automatic guest-interpreter sampler are separate capabilities. The owned
register interpreter is one opt-in sampler. It stays disabled until
`EnableOwnedRegisterSampling` accepts the active VM capture session and nonzero
finding, investigation, interpreter, and bytecode identities. Reconfigure clears
that opt-in. While enabled, `SampleOwnedRegisterInvocation` runs the compiled
`owned-register-v1` program and is the observation path that calls
`RecordVmDispatchSample`. Each invocation emits one dynamic `vm_finding` labeled
`owned-register-v1`, then one sample per committed instruction. The program
counter is that fixture's instruction index. The handler index copies the
fixture opcode. Operand values are not copied. Further steps past the 16-sample
budget stay on the dispatch-loss counter and publish as one vm gap. A full
probe queue counts those steps on `DroppedCount` and returns the budget slot.
Two further opt-in shapes read captured bytes and call the same writer.
`javascript-switch-dispatch-v1` steps a typed-array checkpoint whose bytes are
opcodes 16–19. Its program counter is the opcode byte index.
`wasm-br-table-dispatch-v1` steps the first function of a Wasm module when that
body decodes inside a fixed opcode subset and contains `br_table`. Its program
counter is the module byte offset. The handler index copies the opcode. A walk
stops after 32 committed steps; if the program has not halted, one extra
dispatch loss is counted. Both stay disabled until their Enable call accepts
the VM session and nonzero finding, investigation, interpreter, and bytecode
identities. Reconfigure clears them. Ignition, Liftoff, TurboFan, and every
other interpreter shape still have no sampler. A detected dispatch loop, a high
static score, or a retained buffer that does not match these shapes does not
produce a program counter.

A workspace with no admitted samples and no dispatch-budget loss retains static
handlers and the explicit `sampler-unavailable` omission. Its detail says that
no samples were kept and what a person can do with a released browser: start a
session with Wasm dispatch sampling on, or arm the script's sites. It names the
case where the sites were armed and recorded nothing, and the one where the
browser can sample no site of the script.
A budget gap records that observations were dropped after the writer admitted
its 16-sample cap. That omission is present when the capped trace still holds
some samples, and it replaces `sampler-unavailable` when every observation was
dropped. The host-links report keeps `guest_position` null and
`dispatch-samples-unavailable`. VM Lab labels that report static-only so a
list of unknown network edges is not mistaken for an empty workspace or a
recovered guest PC. Since producer 2.25.0 `summary.empty_reason` says why
`workspaces` is empty: `nothing-recorded`, `not-analyzed` when a stored script
or module could not be read or analyzed, or `no-interpreter-found`. It is null
when there is a workspace. The stdout fixture export below demonstrates
the transport/consumer contract. The owned-register opt-in runs that register
program into the renderer queue. The page shapes run only when their opt-in is
enabled and a captured buffer matches. Rebuilding the browser does not sample
Ignition or compiled Wasm. `reb-native-vm-fixture --emit-dispatch-events-v1`
is the offline way to prove this consumer with real samples and no browser.
`javascript-switch-dispatch-v1` and `wasm-br-table-dispatch-v1` are separate
probe opt-ins; that CLI does not emit them.

A future native adapter must first establish exact captured interpreter and
bytecode identities, invocation boundaries, PC units and the observed dispatch
site. It must emit bounded, opt-in, non-blocking records with explicit losses,
retain native host-call parentage, and remain allocation-free while inactive.
It must not infer an instruction-index PC from a source offset, static switch
case, host call, shared frame, request ID, URL or time proximity. The arbitrary
JavaScript/Wasm runtime does not expose a universal guest PC; interpreter-specific
semantics require a separately reviewed implementation, not enabling a flag.

The owned-register probe opt-in is accepted by the admission harness: disabled
by default, one invocation marker, instruction-index program counters, a visible
16-sample gap, and a full-queue drop that returns the budget slot. The two page
shapes are accepted there the same way, including the typed-array entry for the
JavaScript program and `ObserveCapturedWasmModule` for the Wasm module. The
Wasm bytes reach that entry from Chromium patch
`0016-sample-wasm-br-table-dispatch.patch`, which calls it before artifact
capture is gated. That patch has not been replayed on the pinned Chromium
checkout in this change. A Brave/Xcode build is still required to prove a live
page typed array and a live `WebAssembly.compile` produce the same program
counters. Ignition and Liftoff remain an open gap, not a successful empty trace.

## Owned producer and instruction units

The explicit `reb-native-vm-fixture --emit-dispatch-events-v1` mode executes only
the two compiled repository-owned fixtures. It does not attach to a browser,
enable CDP, evaluate a captured source, modify baseline tabs or discover targets.
It captures each native instruction in fixed recorder storage, then exports one
invocation marker followed by one `MakeVmDispatchSample` event per instruction.
No file/socket I/O occurs during fixture dispatch. Existing disabled, batch and
interactive helper modes are unchanged; no event export occurs implicitly.

All arguments below are required exactly once. Identity arguments are canonical
nonzero uint64 values, selected explicitly by the researcher. They are reference
claims, not verification that a supplied artifact came from the native runtime.
The output is an ordinary native event stream consumed by the existing broker:

~~~sh
build/reb-native-vm-fixture --emit-dispatch-events-v1 --fixture register \
  --session-id 101 --navigation-id 102 --frame-id 103 --invocation-id 104 \
  --finding-id 105 --investigation-id 106 \
  --interpreter-artifact-id 107 --bytecode-artifact-id 108 \
  | build/reb-event-broker --store /private/disposable/events.jsonl
~~~

Use a fresh disposable evidence store. The broker's retained JSONL, rather than
successful stdout writes, establishes delivery. Export failures are not retried.
`stack` selects the other fixed program. Both execute nine instructions with
PCs 0,1,2,3,4,5,6,8,10, opcodes 1,1,2,3,4,5,6,7,8 and fixed input 7/5.
PCs are instruction indices, never offsets into the serialized program manifest.
The producer's handler index is its compiled opcode selection.

The first event is an existing version-1 `vm_finding`: invocation kind, unknown
host runtime, observed confidence, dynamic flag, zero source/count/reserved
fields, nonzero finding/investigation/invocation IDs, related bytecode ID, and
exact `owned-register-v1` or `owned-stack-v1` label. Each sample's
`parent_event_id` points to that marker. The analyzer checks the complete typed
payload, matching source artifact, session/navigation/frame/process,
finding/investigation/bytecode IDs, and earlier exact parent event. Only this
explicit bound declaration yields `instruction-index` plus the original
`invocation_id` and `invocation_event`. A matching label or frame alone does not.
Absent/invalid marker evidence keeps units `unknown` and both invocation fields
null. The sample itself can still be retained with unknown units.

The inert [reference fixtures](../tools/fixtures/native-vm-dispatch/references.json)
bind exact source hashes to the owned program manifest. They describe native
opcode 1–8 and can supply static source rows for the synthetic integration test;
they are declared reference sources, not captured JavaScript execution.
The analyzer never executes them. Existing JavaScript demo opcodes 80–83/16–19
are not renamed to make native samples appear to match.

## Bounded interpretation

The v2 shape includes closed effect, byte-coverage and traversal records for
subsequent analyzers. Empty `effects` does not mean no state effects. Without a
supported attribution, characterized bytes remain zero, all retained snapshot
bytes remain uncharacterized, and coverage is partial. An instruction-index PC
cannot characterize a byte without a separate verified mapping.
`uncharacterized-bytecode` names this limitation when bytes are present.
Traversal defaults to an `entry-unavailable` frontier and `complete:false`.
A WebAssembly module with static dispatch arms and no runtime snapshot uses
`static-module-only` instead of an empty `snapshot-unavailable` frontier.
These fields never promote a handler to universally confirmed semantics.

The UI shows sampled PC with units, selected handler index and bytecode artifact
ID on each matching handler row. It displays at most four position summaries
per row and reports additional accepted/retained counts. The selected-handler
inspector pages through every retained sample in groups of 32 and exposes its
complete recorded fields. Missing positions are explicitly unknown.
Malformed refreshes retain the last valid workspace and detection findings.

## Universal VM shape

Protection VMs differ in bytecode. The pieces a researcher can ask about stay
the same:

1. Guest program. The bytecode or word stream the dispatcher reads.
2. Virtual PC. The guest position of the current word, in that program's units.
3. Dispatcher and handler table. An opcode or selector chooses a handler-table
   entry.
4. Machine state. A stack, registers, or both.
5. Host bridge. Imports or JavaScript builtins the guest calls.

A static `br_table`, JavaScript `switch`, or `call_indirect` is only piece 3
until something proves the others. Arm count is not an ISA size. This producer
does not assume a fixed opcode cardinality and does not score site names.

## Evidence class

`evidence_class` is one closed claim about a workspace. The same vocabulary,
except `guest-opcode-isa`, labels each static dispatch candidate. A candidate
is never a proven guest ISA.

| Class | What it claims |
| --- | --- |
| `guest-opcode-isa` | A retained sample whose units are `instruction-index` or `byte-offset` binds one opcode to one handler, or an exact-hash owned effect declaration does. Repeated selectors and `unknown` PC units do not. |
| `handler-table-candidate` | Static selector arms map to entries: a `br_table` with at least 32 explicit arms, or integer JavaScript cases. Not a guest ISA. |
| `call-indirect-table` | A `call_indirect` or an element/funcref segment. Targets are not guest opcodes. `arm_count` stays null when the selected entry is dynamic. |
| `cff-helper` | A `br_table` with fewer than 32 explicit arms. Ranking demotes it behind larger in-loop tables. Not a guest ISA. |

The 32-arm cutoff is the major-table rank from dispatch inventory v1. It
separates small state-machine helpers from larger static tables. It is not a
claim that a VM has 32 opcodes. A table of 100 or more arms and an 11-arm
helper fall on opposite sides of that cutoff. The larger site stays
`handler-table-candidate` until samples or owned effects prove a guest ISA.

`sampler-unavailable` and `static-module-only` stay an omission and a frontier
reason. They are not evidence classes. A static-only workspace keeps unknown
guest PCs. `model` stays `stack`, `register`, or `unknown`. `unknown` means
stack or registers are unproven. `machine_state.register_count` and
`machine_state.stack_observed` appear only when effect cells name those
spaces. A null register index does not invent a register file. Spelling in a
page script does not fill `machine_state`.

`handler_tables` lists every ranked dispatch site, then every active element
table. Each `br_table` records an exact `arm_count` and clusters selectors
that share a label depth. `selector_count` is exact and `selectors` lists
every index. The flat handler list keeps every arm and emits the ranked site
first. Element clusters group duplicate funcref slots. They are
`call-indirect-table`, not opcodes. Producers before 2.21.0 kept 8 ranked
sites, 4 element tables, 1024 clusters per table, 32 selectors per cluster
and 1024 handlers; their documents stay valid.

Element selectors are real table slots. Producer 2.9.0 places each active
segment at its evaluated offset (`i32.const`, a defined immutable constant
global, or extended-const arithmetic over them), in segment order, so a later
segment overwrites an earlier slot and a segment at offset 1 starts at slot 1.
Earlier producers numbered slots from 0 across the merged segment list, which
shifted every slot of an offset segment. `segments` lists each active segment
with `placement` `placed`, `relative` (the offset reads an imported global,
directly or through a defined global, so its slots are unknown and are not
clustered), `out-of-range` (the segment ends past the table's declared
minimum, so it is not placed), `unreached` (an earlier segment is out of
range, so instantiation traps before applying this one) or `unresolved`.
Every active segment is listed and `omitted_segment_count` is 0. Passive
and declared segments fill no table and are not listed. `entry_count` counts placed slots whose
function is statically known; a `ref.null` item empties a slot and any other
non-`ref.func` item leaves the slot's function unknown. Every table is expanded
into a handler table and matching slots whatever its size. Producers before
2.21.0 listed 64 segments and counted the rest, and left a table of more than
1,000,000 placed slots unexpanded under an `element-table-limit` omission.

## Dispatch classification

Producer 2.9.0 copies the analysis result's
[`dispatch_classification`](vm-dispatch-classification-v1.md) onto each
workspace. Only `interpreter-candidate` sites, a cursor-like selector re-derived
in a loop or each step of a threaded chain or cycle, can carry guest-opcode
claims:

- JavaScript handler recovery is unchanged and alone decides tier and score.
  The opcode-claim gate is a post-filter on its handlers: a switch case
  survives only at an interpreter-candidate switch, a table entry only when the
  region (nested functions included) dispatches through that table's own
  binding at an interpreter-candidate site, including from the table's own
  handlers or through a self call `h = h(s)` tied to it. The gate resolves a table name to
  its declaring function scope, so a nested function's own `ops` is a
  different table. Each removed claim adds why: a router, a site that is not a
  cursor-advancing loop, a table with no structural classification, a table
  binding that cannot be resolved with certainty, or a site not classified
  because of the work limit.
- The gate reads the full classification from the same metered run that
  produced the analysis, not the listed sites and not a second pass.
- When the gate removes handlers, the workspace records the `handler-withheld`
  omission with their count instead of `handler-unavailable`, and the analysis
  keeps the tier recovery decided.
- Wasm arms keep their physical selector indexes. A retained sample proves
  `guest-opcode-isa` through an arm only when the arm's site is an interpreter
  candidate. A residual unknown counts retained sites that are not.
- Older documents without the field keep their original rules.

The viewer recomputes each site's role from its three fields, so a document
cannot assert an interpreter role its structure does not support.

A workspace with no recovered arms omits `evidence_class`. That absence is not
a guest ISA and not an empty workspace; `handler-unavailable` still names the gap.

### Worked static module

A static pass over one captured module
(`sha256 b9613db05423e4f5619fe2bd69ccc55fb6eb4ae7fa362731ad38aee4e2ad5c94`)
counted 731 `br_table` sites, 47 of them with at least 100 explicit arms. The
largest were function 248 (747 labeled arms, 742 unique targets), function 631
(746), and function 703 (599). One funcref table had 170 slots and 153 unique
functions. No plaintext guest bytecode stream was present, and no guest opcode
ISA was proven. For that binary the five pieces were: guest program absent as
plaintext, virtual PC unproven, handler table present as Wasm dispatch
surfaces rather than opcode-to-handler, stack or registers unproven, host
imports present.

Those counts are an honesty example. Scoring does not look for a site name, a
hash, or an opcode count of 11, 100, or 747. The same ladder on that shape
ranks each ≥100-arm site ahead of an 11-arm helper, labels the large sites
`handler-table-candidate`, the small site `cff-helper`, and the funcref table
`call-indirect-table`, and refuses `guest-opcode-isa`. The module bytes are
not in this repository. Producer version 2.5.0 emits the class.

## Observed claims and nested guests

Producer 2.12.0 adds two optional fields that interpret retained runtime rows.
Neither changes a handler row, a sample, the evidence class, the tier or the
score. Both are derived only from rows retained in the same document, so every
event identity they name resolves to a row the viewer already holds. When a
stream's 4096-row retention limit is reached, claims cover only the retained
prefix and the existing limit omission names the rest.

`observed_claims` lists every claim. One claim aggregates the retained
rows of one stream that agree on site, selector, opcode and handler. Its
`confidence` is always `observed`, never `structural`. A claim exists only at
an interpreter-candidate site of the same metered classification:

| `stream` | Rows | Site | Selector | Opcode | Handler |
| --- | --- | --- | --- | --- | --- |
| `native-guest` | `native_guest_samples` | `exact` function and module offset | br_table selector | opcode the adapter decoded from the guest snapshot | `br-table-arm` |
| `native-wasm` | `native_wasm_observations` | `exact` | br_table selector | null; a selector is not a guest opcode | `br-table-arm` |
| `native-wasm-indirect` | `resolved` rows of `native_wasm_indirect_observations` | `exact` | table slot | null | `table-entry`: table and callee function |
| `native-js` | `native_js_observations` | `exact` site anchor | integer selector | the selector, the dispatched case value or table index | `switch-case`, `compare-case`, or `handler-span`, the invoked or picked function's bytes |
| `dispatch-sample` | native JavaScript `samples` | `sole-interpreter-candidate` or `artifact` | null | sampled opcode | `handler-index`, the sampler's selected handler |

Producer 2.17.0 adds `native-js`. Each row of `native_js_observations` is one
[native JavaScript dispatch record](native-js-dispatch-v1.md) of this
artifact's script text in the artifact's session. A document's record must
also be of the artifact's frame; a worker's or worklet's joins the text
wherever it was captured (see producer 2.23.0 below). The record's
UTF-16LE SHA-256 and length equal the artifact decoded as strict UTF-8 with
one leading U+FEFF removed. Its UTF-16 anchor and handler positions are mapped
back to artifact bytes; a position that is not a UTF-16 boundary of that text
makes the record invalid. A row joins the classified site with the same
`location.anchor_offset`, or with that byte among its
`location.read_anchor_offsets`, and the same shape, so its claim names that site
exactly, with line, column and the row's `anchor_offset`. Only an integer
selector is an opcode. A
`switch` claim's static claim is the case of that value inside that switch and
outside every switch nested in it (`agrees`, or `withheld` or `absent` without
one). An indexed-call claim's static claim is the table entry for the opcode: it
`agrees` when the entry's bytes contain the invoked function's span and
`disagrees` otherwise, including a handler outside this script, as when a table
entry was replaced at run time. `native_js_observation_count` counts every
accepted record; at most 4096 rows are retained. Producer 2.23.0 shares those
rows evenly between the contexts the records ran in, and what a small context
leaves goes to the larger ones, so a busy document cannot take a worker's
rows. Each context keeps its first records. `native_js_contexts` lists every
context in the order first seen, with its `realm`, `context_id`,
`owner_context_id`, `accepted_count` and `retained_count`. Earlier producers
kept the first 4096 records of all contexts together and have no such list.

Producer 2.18.0 reads payload version 2, which records every dispatch of up to
256 armed sites. Its rows take any `site_slot` from 0 to 255, its
`site_sample_index` is the record's u32 ordinal among its site's records in the
configuration, and its `sample_index` is null. A version 1 row keeps its 8
slots, its per-site index below 64 and its per-configuration index below 256.
The arming export lists at most 256 sites.

Producer 2.22.0 reads payload version 3, whose rows can also have the shapes
`indexed-read` and `compare-chain`. An `indexed-read` row at an aliased or self
call gives a `handler-span` claim, compared as an indexed-call claim is: it says
which handler the read picked, not that the handler was called. A self call's
claims are kept apart by read, so they show which handler picked the next one.
A `compare-chain` row gives a `compare-case` claim with the compared value; it
does not say which arm ran, and recovery names no handler for an if ladder, so
its static claim is never `agrees` or `disagrees`.

Producer 2.23.0 reads payload version 4 and adds three fields to every native
JavaScript row. `realm` says where the dispatch ran (`document`,
`dedicated-worker`, `shared-worker`, `service-worker`, `worklet` or
`audio-worklet`). `context_id` is the record's `frame_id`: the document's frame,
or the worker's own context, which is the execution context of its
`script_compiled` records and a `frame_id` filter of `get_events`.
`owner_context_id` is the `context_id` of the document or worker that created
it, or null. A document's row needs an artifact of its frame; a worker's row
joins every artifact of the session with its text, so a page and a worker that
run one script share a workspace and its claims, and the rows tell them apart.
Nesting links two activations only in one thread and one `context_id`. Rows of
earlier producers have none of the three fields and were documents'.

Producer 2.24.0 counts a malformed worker or worklet record of this text as
`native-js-observation-invalid` whatever its frame, such as a dedicated
worker's that names no owner; earlier producers counted it only in the
artifact's own frame. It also adds the `native-js-dispatch-quiet` omission
[below](#observed-claims-and-nested-guests).

Producer 2.19.0 reads a native Wasm `sample_index` as its capture
configuration's ordinal for that stream, from 0 to 4294967294, because the
browser now paces each stream per one-second window instead of keeping its
first 16 samples. Documents from earlier producers keep indexes below 16 and
stay valid.

Producer 2.20.0 lists every site of its `dispatch_inventory` and
`dispatch_classification` and every refused site of its JavaScript arming
export, so their `omitted_site_count` and `omitted_refused_count` are always 0.
Earlier producers listed 256 sites and 64 refused sites and counted the rest;
their documents stay valid.

Producer 2.21.0 keeps every row its static and observed passes derive, so no
count stands in for a dropped list: every opcode handler, arm cluster,
selector, ranked handler table, element table and segment, snapshot,
unknown, observed claim, nested guest and inner opcode, traversal instruction,
edge and frontier row, and byte-coverage attribution and omission. It no
longer writes the `handler-limit`, `unknown-limit`, `snapshot-limit`,
`workspace-limit`, `dispatch-site-limit`, `element-table-limit`,
`observed-claim-limit` or `nested-guest-limit` omissions, the byte-coverage
`attribution-limit`, `omission-limit` or `snapshot-limit` omissions, or the
traversal's `instruction-limit` or `frontier-limit` frontier rows. The captured
module preview carries the whole dispatch instruction. Earlier documents, with
those limits and counts, stay valid. Runtime row streams keep their 4096-row
retention and name the rest as before.

A JavaScript dispatch sample names its interpreter artifact, not a dispatch
site. Its claims attach only when the artifact has an interpreter-candidate
site. They name that site only when the complete classification (no omission
other than `handler-binding-unproven`) has exactly one; otherwise the site is
null and attribution is `artifact`. WebAssembly claims need an exact site, so
Wasm `vm_dispatch_sample` rows and caller reports never become claims.

`events` lists the first 8 supporting event identities in row order and
`sample_count` counts every supporting retained row. `static_claim` compares
the claim with the unchanged static claim and is recomputed by the viewer:

- JavaScript: the surviving handler row for the same opcode `agrees` when it
  names the observed handler (a table entry's `handler_index`, or a switch
  case's own value) and `disagrees` otherwise. With no surviving row, an opcode
  that recovery found and the claim gate removed is `withheld`; any other is
  `absent`.
- WebAssembly: the static row for the observed arm (same site, `opcode` equal
  to the selector) `agrees` when the guest opcode equals that selector and
  `disagrees` when the adapter decoded another guest opcode for the same arm,
  as with a masked or decoded opcode stream. A physical observation names no
  opcode and only agrees. A default arm and an arm outside the retained
  neighborhood or handler budget have no static opcode claim and are `absent`.

- WebAssembly `call_indirect` (producer 2.14.0): the static claim is the
  element segments' entry for the observed slot of the site's table, from the
  same metered table layout as `handler_tables`. A placed function `agrees`
  when it is the observed callee and `disagrees` otherwise; a placed null slot
  that ran a function `disagrees`. `opcode` is the slot, `handler_index` the
  placed function (null for a null slot) and `byte_offset` the site. A table
  filled at run time, through a relative, unresolved or passive segment or an
  unexpanded oversized table, or an entry whose function is not statically
  known, is `withheld` for an unplaced slot. Any other unplaced slot is
  `absent`. The viewer checks the comparison for consistency and against every
  listed element cluster that holds the slot, since clusters of producers
  before 2.21.0 list at most 32 slots.

A disagreement never edits either claim. It adds one residual unknown that
counts the disagreeing claims, so coverage stays incomplete. Rows that cannot
supply a claim stay retained and are counted: `observed-claims-not-interpreter`
for native rows at a site that is not a classified interpreter candidate,
`observed-claims-unresolved-callee` for `call_indirect` rows whose entry was
null, out of bounds, from another instance or unresolved,
and `observed-claims-unsited` for dispatch samples without a usable site.
Producers before 2.21.0 kept 256 claims and named the rest
`observed-claim-limit`. Native JavaScript rows add
`native-js-observation-unsited` (no classified site of that shape at the
anchor) and `native-js-selector-not-integer`; malformed records of this text
are `native-js-observation-invalid`, and retention past 4096 rows is
`native-js-observation-limit`, whose detail names the contexts that lost rows
and how many each kept. Renderer losses named by
`native_js_dispatch_*` gaps in the artifact's session become one
`native-js-dispatch-incomplete` omission listing each reason and count. The
analysis input coverage counts records whose script text no analyzed
JavaScript artifact has as `native-js-observation-unmatched`: none of their
session and frame for a document's record, none of their session for a worker's.
The workspace of a script an armed site names also carries a
`native-js-dispatch-quiet` omission when a context of its session compiled it
and has neither a record nor a gap for one of its armed sites
([quiet sites](native-js-dispatch-v1.md#quiet-sites)). It is not a known loss.

`nested_guests` lists every inner interpreter. For WebAssembly, a
native guest activation becomes a nested guest when its invocation marker
names a nonzero `parent_invocation_id` whose rows are retained here, and both
activations share session, process, renderer thread and instance, the parent
began first, both sites are interpreter candidates, the child runs at another
dispatch site, and the child's first guest buffer (memory, base, length)
differs from the outer dispatch's. A child at the parent's own site is a
reentrant activation of one dispatcher, such as a guest call, and is not
nested. The outer handler is the parent's last retained dispatch sample before
the child's invocation marker. When the child's version-2 or 3 marker names the
parent dispatch exactly, that sample must be the named one and `basis` is
`exact-parent-dispatch`; a named dispatch that was lost or is contradicted by a
later retained parent dispatch leaves the child unproven instead of falling
back. Version-1 markers, and markers whose renderer could not resolve the
parent dispatch (it is 0), use sequence order: `basis` is `contiguous-sequence`
when every renderer sequence number between them is retained and none is a gap
or another guest dispatch; otherwise it is `nearest-retained`, which does not
prove the exact driving dispatch. A window of any length is checked.
Producers before 2.15.0 never write `exact-parent-dispatch`. The inner side
lists every observed opcode, with `omitted_opcode_count` 0, and its retained
samples. Other activations that name a parent are counted as
`nested-guest-unproven`. Producers before 2.21.0 listed 64 nested guests and
64 inner opcodes, counted the rest under `nested-guest-limit` and
`omitted_opcode_count`, and left a window longer than 4096 events, or past
65536 lookups shared by the workspace, `nearest-retained`.

Live capture names each activation's parent and exact outer dispatch (see
[native guest observations](native-wasm-guest-v1.md#parent-activation-and-exact-outer-dispatch)).
A version 2 adapter configures up to eight dispatch sites of one module, and
each version 3 invocation marker names its site. Producer 2.16.0 reads those
recipes: a sample is admitted only at the site its marker names, so an inner
interpreter at one configured site links to the outer handler at another
through the exact parent dispatch. Producers before 2.16.0 accept only
version 1 recipes and version 1 or 2 markers. A live reentrant activation at
one site, such as a QuickJS guest call, still names its parent in its rows but
is not a nested guest. JavaScript samplers record no dispatch site, handler
location or call stack. The analyzer path is exercised with owned synthetic
programs in `vm_opcode_observed/tests.rs`; its exported store backs the rendered VM
Lab acceptance.

Producer 2.17.0 also links JavaScript nested guests through native JavaScript
records, with `runtime` `javascript`. Rows group into activations by session,
process, renderer thread, `context_id` and activation ID. An activation whose first retained
row names a nonzero `parent_activation_id` is a nested guest when the parent
activation's rows are retained, the parent's last row before the child's first
is at another interpreter-candidate site, and neither site is `threaded`: a
threaded handler cycle calls handler from handler within one guest, so that
parent relation is not nesting. A child at the parent's own site is a reentrant
activation and is skipped. The outer side names the parent activation, its site,
that dispatch event, selector and handler; `basis` is computed as for Wasm. The
inner side lists the child's site, first event, retained rows and integer
selectors. A parent is the nearest enclosing armed frame at the child's first
dispatch, a call-stack relation; rows whose parent was unknown or whose search
was truncated never link. Activations that name a parent but fail a rule are
counted as `nested-guest-unproven`.

A parent with an `indexed-read` row before the child's first row never links
either (producer 2.22.0). A `switch` or `indexed-call` row is written where the
handler starts; a read row is written where the handler is picked, and the
program can pick another or call something else before it calls this one. Which
handler was running is then unknown, so none is named.

### Native JavaScript arming export

A JavaScript workspace with at least one interpreter-candidate site carries
`js_dispatch_arming`: the `native-js-dispatch-sites-v1` site file for its
interpreter candidates, at most 256 entries in source order, from the full
classification. A self call takes one entry for each read that feeds it, and
none when they do not all fit. Each site names the artifact, its raw digest and
static `byte_offset`, the shape, the decoded text's UTF-16LE SHA-256 and length,
and the UTF-16 anchor. `file` is the exact canonical file text (sorted keys, no
whitespace, as base::JSONWriter writes it), or null when nothing can be armed.
Its size follows from its sites, about 280 bytes each, so 256 sites stay inside
the 128 KiB a site file holds.
Every interpreter candidate that is not armed is listed in `refused` with
`js-dispatch-shape-unobservable` (an optional chain, a self call with an unknown
source of its next handler, or an if ladder whose first test does not stand for
the chain; before 2.22.0 every aliased call, self call and if ladder),
`js-dispatch-anchor-unresolved`, `js-dispatch-read-shared` (its read already
arms another site), `js-dispatch-site-limit` past the 256 sites a site file can
arm (the record's one-byte slot), or
`js-dispatch-source-not-utf8`. `omitted_refused_count` is always 0; earlier
revisions listed 64 refused sites and counted the rest there. An if ladder that
may be ordinary code over a buffer is not a candidate and is listed there too,
with its [`js-dispatch-ladder-*` reason](vm-dispatch-classification-v1.md#if-ladders).
Since producer 2.24.0 a `switch` candidate over an array walked like ordinary
data is listed there with a
[`js-dispatch-switch-*` reason](vm-dispatch-classification-v1.md#switches-over-a-buffer)
and its site entry, for arming by hand.
A workspace with only such ladders and switches carries `js_dispatch_arming`
with no sites. The file is served by `get_vm_opcode_workspace`;
for example `reb-api get_vm_opcode_workspace` piped to
`jq -r '.workspaces[] | select(.interpreter_artifact_id == "12") | .js_dispatch_arming.file'`
writes it for `REB_NATIVE_JS_DISPATCH_SITES`. Exporting arms nothing.

VM Lab shows both lists, and for JavaScript the armable probe sites and file
text, on a Runtime claims tab. A contradicting claim keeps
both statements and an amber rule; each nested guest names the inner site,
invocation and buffer, the outer site, handler and dispatch event, and its
basis. The tab appears only when the workspace carries claims, nested guests
or a claim omission.

## Validation

`make native-tests` rejects short and dirty-reserved dispatch payloads.
`make native-vm-recorder-check` runs both owned producers through the broker and
checks all 18 dispatch records, scope, marker, fields and invalid CLI arguments.
`make e2e` additionally binds the inert reference sources and checks the actual
analyzer's handler counts, exact source digest, samples, PC units and incomplete
byte coverage. Rust workspace tests exercise identity mismatch, malformed and
truncated payloads, unknown opcodes, scoped marker mismatch, retention bounds,
all-sample counts, content digest/schema validity and v1 rejection. UI contract
tests cover sample projection, strict v2 validation and preserved failure state.
`make native-js-golden-check` runs the actual C++ native JavaScript dispatch
encoder over the owned two-level fixture through the Rust store, workspace and
schema, the shipped viewer and the Python store validator, including every
malformed payload and envelope case. These checks prove the contracts, not that
a rebuilt browser emitted the records.

## Captured module instruction preview

A WebAssembly workspace may expose `captured_module_preview`, the bytes of the
dispatch instruction shared by the most selectors (then lowest offset). Its
`artifact_id` is the interpreter module, `byte_offset` is the original module
offset, and `byte_count` is the complete instruction size. `preview_hex` holds
the whole instruction and `truncated` is false. Producers before 2.21.0 kept
4096 bytes and set `truncated` when they cut a suffix; those documents stay
valid. The workspace source digest identifies the full captured module, not a
digest of this slice.

This is source evidence, not a runtime memory or guest-bytecode snapshot. It does
not populate `snapshots`, `bytecode_artifact_id`, snapshot counts, byte coverage,
or traversal inputs. Missing runtime bytes retain their explicit omission even
when the module instruction preview is visible.

The optional `dispatch_inventory` is the same static inventory exposed in the
VM detector's `frontend`. It counts all decoded `br_table` and `call_indirect`
sites, including those outside loops, and lists every one of them, ranked.
`site_count` is the complete decoded count and `omitted_site_count` is always
0. VM detector producers before 1.13.0 retained at most 256 ranked metadata
records, counted the unlisted ones in `omitted_site_count` and added
`dispatch-inventory-limit` to coverage omissions. `arm_count` is the number of
explicit `br_table` targets, excluding the default, and is null for
`call_indirect`. `unique_target_count` is the number of distinct Wasm label
targets for a `br_table`, including the default, so repeated arms cluster; it
is null for `call_indirect`. `element_fanout` counts static funcref initializers
in active element segments for that `call_indirect` table. It is null when that
table has no active segment, when the segment is passive or declarative, or
when the site is a `br_table`. Fanout does not fill in `arm_count`. Owned
fixtures and live captures use these same fields.

Ranking v1 orders in-loop sites before non-loop sites, then sites whose scale is
at least 32, that scale, function structural score, IP-like local/global
read/write pattern, loop depth, function body size, small-site scale, and
lowest module offset. Scale is `arm_count` for `br_table` and `element_fanout`
for `call_indirect`, or zero when fanout is unknown. `selected_byte_offset`
names the top in-loop site, or null when none exists. A `br_table` below 32
arms is `cff-helper-candidate`: a CFF or relooper candidate, not proof of CFF.
A `br_table` at or above 32 arms is `dispatch-candidate`: a handler-table
candidate from selector index to Wasm branch target. Repeated labels do not
demote that site and do not prove a guest ISA. `call_indirect` is
`indirect-handler-candidate`, a funcref-handler candidate. A proven guest
opcode ISA is not emitted from static arms. It would require guest
program-counter and bytecode-stream evidence, which this inventory does not
invent, and it does not invent registers or a guest stack. The ranking does
not increase the detector's confidence or score. A Wasm `candidate` with an
in-loop dispatch can expose a static workspace even without sufficient
independent evidence for `likely-vm`.

The UI's Dispatch sites panel lists the bounded inventory and can select an
already retained site. Each collapsed summary shows the rank, explicit arm
count and unique branch targets or the static element fanout, and one of the
three candidate labels. The ranked default row starts open. Enter or Space on
Select retained site clears a handler filter that hides that row, then selects
it. Unrelated sites remain outside the retained neighborhood; listing metadata
never expands the neighborhood or runs the module. A refresh preserves an
explicit retained-handler selection. The initial listing emits the ranked site
first, even when a smaller site occurs earlier in the same function. Static
selectors still do not prove guest opcode binding without samples.

A WebAssembly workspace keeps static arms from the detector-selected function
and from a bounded neighborhood of that function: direct calls within three
hops, either direction, and functions named by element segments of tables those
functions use with in-loop `call_indirect`. Every function of that
neighborhood and every site of each such function is retained, with the
selected ranked site first, and each site's arms are expanded lazily; a large
table does not allocate one arm array per site or stop module decoding. In-loop
dispatch functions more than three hops away stay out under
`dispatch-neighborhood`. Producers before 2.21.0 kept 32 functions and 1024
sites per function (`dispatch-site-limit`) under a global 1024-handler budget.
Selector numbers remain `inferred` and local to one `br_table`. Default and
`call_indirect` arms stay `unknown`. An observed sample binds an opcode only
when that number appears on one static arm; a repeated selector stays unbound.

`captured_module_preview` is still the one dispatch instruction shared by the
most retained arms, then the lowest module offset. When no runtime snapshot was
retained, guest-byte traversal does not start. The frontier reason is
`static-module-only`, and coverage records `static-module-dispatch` beside
`sampler-unavailable` and `snapshot-bytes-unavailable` when those absences
apply. Module offsets are not a guest PC, and characterized bytes stay zero.

## Retained guest-byte coverage

`coverage.handler_count` remains a separate table count. The progress fraction is
`characterized_bytes / retained_snapshot_bytes`, or zero without retained
bytes. `uncharacterized_bytes` is the remainder. The denominator counts only
verified snapshot previews, the first 4096 bytes of every snapshot; the
snapshot artifact itself is stored whole. It is not the original allocation
size, opcode count, or runtime execution coverage. Producers before 2.21.0
counted 16 snapshots.

Attributions name their snapshot artifact, byte offset, byte size, opcode,
opcode/operand role and evidence class. Byte counts are the union of retained
ranges within each artifact; repeated ranges do not increase coverage. Ranges
past the preview are rejected and named, never counted as retained bytes.
The producer retains every attribution record and every omission. Producers
before 2.21.0 retained 4096 attributions and 256 omissions and named the rest
`attribution-limit` and `omission-limit`.
The UI independently checks opcode bytes, nonoverlapping instruction spans,
operand boundaries and union counts before accepting a document.

Complete byte coverage requires nonempty retained bytes, zero uncharacterized
bytes, no omissions, and no residual unknowns. A 100% retained-byte fraction
can still be partial when the snapshot was truncated or an unknown remains.
`uncharacterized-bytecode`, `snapshot-preview-truncated`,
`snapshot-bytes-unavailable` and `attribution-outside-preview` make those gaps
visible. A static-only initializer retains its distinct omission instead of
also being described as an absent runtime snapshot. No source decoder, native
instruction-index mapping or missing operand layout is invented for coverage.

## Declarative owned effects

The producer attaches bounded effect rows only for the exact full source hashes
of the repository-owned [declarations](../tools/fixtures/vm-workspace-effects/README.md).
Their closed vocabulary describes operands, declared reads/writes, control flow,
and optional atomic/superoperator spans. It contains no expression, script,
import, decoder, evaluator, or arbitrary identifier execution surface. Operand
bytes use only the explicitly owned unsigned little-endian layout; null sizes,
locations, indices and values remain unknown. Static operand-width guesses and
changed snapshot cells are never substituted for missing declarations.

The byte-encoded fixtures declare a literal one-byte opcode and a code encoding.
Only reachable instruction and operand spans are attributed; unknown opcodes,
layouts or truncated instructions stop the corresponding path. This is
structural characterization, not execution coverage. Native reference fixtures
retain instruction-index units and null byte layouts, so they cannot contribute
byte attribution. Inferred effects remain inferred even when the handler has an
observed dispatch sample. Distinct incompatible effect rows are retained; a
contradicted row or inconsistent known meanings prevents choosing one meaning.
Unknown atomic groups and fused instructions stay null.

The effects panel exposes every row's evidence class, operand layout, access
sets and flow without interpreting captured code. All retained declarations are
reachable through 32-row pages; paging does not change the bounded document.
`tools/check-owned-vm-helper.py` verifies native declarations against the same
independent fixed-fixture transition goldens used by the native semantics check.

## Reachable instruction graph

Byte traversal starts only at a source-bound declared byte entry for each joined
snapshot. Native instruction-index samples never supply entry positions. The
walker follows fallthrough, both conditional branches, literal/operand targets,
and calls plus their possible continuation. It does not evaluate predicates,
execute captured code or modules, infer call-stack returns, or run a site decoder.
Unsigned little-endian target operands must fit uint32; unknown/indirect targets
are retained as null edges with `unknown-target` frontier entries.

Each artifact/byte position is visited once; cycles do not imply runtime
termination. Instruction spans cannot overlap. Unknown opcodes, missing layouts,
conflicting effects, truncated instructions, unavailable snapshots, out-of-range
targets, and preview gaps name their frontier reason. All skipped snapshots and
truncated tails keep the graph partial even when a retained prefix reaches halt.
Every joined snapshot is walked and every instruction, edge and distinct
frontier row is kept; the walk ends when no position is left, not at a count.
Producers before 2.21.0 stopped at 16 entries, 4096 instructions, 8192 edges and
256 frontier rows and named the stop `instruction-limit` or `frontier-limit`;
those documents stay valid. A complete graph may
still leave unreachable retained bytes uncharacterized, and sample/analysis
omissions independently keep byte coverage partial.

The UI renders static instruction positions and outgoing edges, followed by the
unresolved frontier. Instruction positions use 32-row pages that expose the full
graph without changing the document. Frontend validation
checks opcode bytes, effect identity, exact implied outgoing edges, nonoverlap,
reachability from entries, complete snapshot entries and resolved destinations.

## Caller-supplied report fallback

The [caller report writer](vm-dispatch-input-v1.md) provides a bounded local
analysis-only import path. Its `vm_dispatch_report` records are not native
`vm_dispatch_sample` events. Optional sample `provenance` preserves the exact
`caller-supplied` source and input/artifact digests; unknown sources fail closed.
Caller reports count toward retained samples but cannot promote a handler,
validate PC units or establish invocation/host parentage. They keep
`caller-samples-unverified`; without native samples the existing native sampler
and host-link omissions also remain. Mixed reports never promote caller-only
opcodes. The UI labels their positions and exposes their provenance audit.

Producer 2.11.0 shares the artifact classification budget with table layout and
the lexical claim gate. The gate indexes complete tokens and lexical extents,
including arrows, implicit function bindings and loop heads. Ambiguous bindings
withhold claims; budget exhaustion remains visible even if a workspace cannot
be completed. See [dispatch classification](vm-dispatch-classification-v1.md).

Producer 2.13.0 recovers function-array tables: a function or arrow
element's opcode is its position in the literal, and the gate requires the
element's AST position to match. Recovery follows a dispatched name through
plain aliases (`t = ops`) and called temporaries (`h = ops[op]; h(s)`), a
rotated selector through every one of its writes, and a selector returned by a
fetch helper. Earlier producers
recovered no handlers for these shapes, so an analysis could demote a real
interpreter to `candidate`. Its gate also keeps the handlers of a threaded
table, one whose handlers return or tail-call `ops[code[pc++]]`, when the
classification proves that chain or cycle is an interpreter candidate.

Producer 2.14.0 reads native `call_indirect` observations into
`native_wasm_indirect_observations` and derives `native-wasm-indirect` observed
claims from them. A threaded or handler-table interpreter whose table is filled
at run time, which static recovery withholds, therefore gets observed handler
claims naming the callee each slot actually ran, compared with the element
segments' claim for that slot. Static recovery, tier and score are unchanged.

Producer 2.15.0 links a nested guest through the outer dispatch its version-2
invocation marker names exactly, with basis `exact-parent-dispatch`; see
[observed claims and nested guests](#observed-claims-and-nested-guests).
Version-1 markers and unresolved parent dispatches keep the sequence bases.

Producer 2.16.0 reads version 2 adapter recipes, which configure 1 to 8
dispatch sites of one module under one shared sample limit, and version 3
invocation markers, which name the configured site at bytes 80..84. A sample
is kept only at the site its marker names, and the adapter's creator may be
at any site. One shared adapter can therefore link an inner interpreter at
one site to the outer handler at another with basis `exact-parent-dispatch`.
Version 1 recipes read as one site, and version 1 and 2 markers as site 0.
See [native guest observations](native-wasm-guest-v1.md#multi-site-adapters).
