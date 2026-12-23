# Native JavaScript dispatch-site probe v1

Status: reviewed design, implemented by V8 patch `0010`, Chromium patch
`0020`, the overlay and the analyzer (probe P3). V8 patch `0023` and Chromium
patch `0066` later removed the sample budgets and raised the site limit from 8
to 256, and V8 patch `0034` added the reads and if ladders described in
[Handlers picked before the call](#handlers-picked-before-the-call); the bounds
below are the current ones. The review was written before
any probe code; [Implementation map](#implementation-map) records what each
layer now does and which acceptance layers remain.

This document answers the bytecode flushing, code cache, compilation-path,
tiering, arming-scope and shape questions for a V8 probe that observes
JavaScript dispatch at the static interpreter-candidate sites the analyzer
already finds. Its conclusion and the conditions it depends on are in
[Verdict](#verdict). The wire, site-file and loss contract is
[native JavaScript dispatch observations v1](../../protocol/native-js-dispatch-v1.md).

Static analysis ([dispatch classification v1](../../protocol/vm-dispatch-classification-v1.md))
classifies every JavaScript dispatch site and gates opcode claims. Runtime
observed claims and `nested_guests`
([workspace v2](../../protocol/vm-opcode-workspace-v2.md#observed-claims-and-nested-guests))
already exist, but for JavaScript they are only artifact-scoped and nesting is
never linked, because nothing observes a live JavaScript dispatch. This probe
closes that gap without page JavaScript, CDP, or the V8 debugger.

## Pinned sources reviewed

| Source | Revision | Scope |
| --- | --- | --- |
| V8 | `20ad8d002c17ccc7ccfbefc6c4dcf1242fe80921` (15.1.206.16) | `src/interpreter`, `src/codegen/compiler.cc`, `src/snapshot/code-serializer.cc`, `src/flags`, `src/heap/marking-visitor-inl.h`, `src/execution`, `src/baseline`, `src/objects/shared-function-info*` |
| Brave patches to V8 | `brave-core` `v1.95.52` `patches/v8/` | `BUILD.gn`, `src/codegen/compiler.cc` (Page Graph hook in `GetFunctionFromEval`), `src/flags/flag-definitions.h` (`additive_safe_int_feedback`) |
| REB V8 stack | `patches/v8/0000` through `0009` | replayed in lexical order on top of the Brave patches |
| Chromium | `151.0.7922.108` | `third_party/blink/renderer/bindings/core/v8/` (`v8_initializer.cc`, `script_streamer.cc`, `v8_code_cache.cc`) |

No Brave patch touches `bytecode-generator.cc`, `interpreter.cc`,
`code-serializer.cc` or the runtime functions. Line numbers below refer to the
pinned V8 tree after the Brave and REB V8 patches.

## Which AST shapes are dispatch sites

The probe instruments all five JavaScript static instructions. Each anchor maps
one V8 AST node, found by its V8 source position, to one static site.

| Static `instruction` | Static `dispatch_kind` | V8 node and position | Probe |
| --- | --- | --- | --- |
| `switch` | `switch_on_value` | `SwitchStatement`, position of the `switch` keyword (`parser-base.h:6476`) | yes |
| `indexed call` (`t[k](...)`) | `handler_table`, or `threaded` in a handler cycle | `Call` of type `KEYED_PROPERTY_CALL` (`ast.cc:1060`); anchor is the callee `Property` position, the `[` token (`parser-base.h:4386`) | yes |
| `indexed call` (`t[k].call(...)`, `t[k].apply(...)`) | as above | `NAMED_PROPERTY_CALL` named `call` or `apply` whose receiver is a keyed `Property`; anchor is that inner `[` | yes |
| `aliased call` (`const h = t[k]; h(s)`) | `handler_table` | the keyed `Property` its temporary was bound to; anchor is that `[` | yes, at the read |
| `self call` (`h = h(s)`) | `threaded` | every keyed `Property` that can supply the next `h`; anchor is each `[` | yes, at every read, or `js-dispatch-shape-unobservable` when one is unknown |
| `if ladder` | `compare_chain` | the first `CompareOperation`; anchor is the start of its variable | yes, when that test stands for the chain, or `js-dispatch-shape-unobservable` |

Optional-chain keyed calls (`t?.[k]()`, `t[k]?.()`), super, private and
spread-through-`%reflect_apply` calls are not instrumented. The analyzer
never arms them and reports them with the same unobservable reason, so a
static interpreter candidate is never silently treated as unobserved. A V8
`Call` position is not used as an anchor: for a keyed call it is the `(` token
but for `t[k].call(...)` it is the `call` identifier (`Token::IsCallable`), so
it is not a stable anchor.

### Handlers picked before the call

Some interpreters choose the handler in one place and call it in another. The
probe watches the place that chooses, because the index is there and the call
no longer has it:

```js
const h = ops[code[pc++]];   // aliased call: the read is armed
h(state);

while (h) h = h(state);      // self call: every `return ops[code[pc++]]` is armed

if (op === 1) { ... }        // if ladder: the first test is armed
else if (op === 2) { ... }
```

A read record means "this index picked this handler". It does not mean the
handler was called: V8 evaluates `ops[k]` without knowing what the program
does with the value. The analyzer owns that link and arms a read only where its
scope graph ties it to a call.

One rule holds for all three. Every form that writes a variable counts as a
write of it: an assignment, a second `var`, destructuring, a loop head, a
function declaration in a block. A variable or table that code outside the
analyzer's view can reach is refused, because its other writes cannot be found:
one at the top level of a script that is not a module, one a module exports, or
one in the scope of a direct `eval`. A `const` that holds a handler or an opcode
stays armed there, since nothing can write it. A name inside a `with` is not
followed.

- **Aliased call.** The temporary is bound once, so one read supplies every
  call of it. A temporary written twice is not a candidate. A read inside its own
  call (`h(s, h = ops[k])`) is refused: V8 has already chosen the callee, so the
  read says nothing about that call. When a temporary is
  called twice, the first call keeps the read and the others are refused as
  `js-dispatch-read-shared`, because a record names one site.
- **Self call.** The next handler comes from a read in the loop function or from
  a read in the handler that just ran. All of them are armed or none: a chain
  observed at some of its reads would look complete and would not be. The
  analyzer must see every one, so it refuses unless the table is a variable
  bound once to a literal whose entries are all functions written there, every
  use of the table only reads an entry or its length (a call in place, such as
  `ops[k](s)` or `ops["push"](f)`, hands the table over as `this`), and every value that can
  reach the variable is a read of that table or ends the chain (`null`,
  `undefined`, a number or a boolean). A table held in an object field
  (`this.ops`) is refused, because its other uses cannot all be found.
- **If ladder.** The first test sees the value every later test compares, if
  nothing changes it on the way. The analyzer checks that the first test begins
  its `if`, that every later test is in that `if` or after it in the same block,
  and that nothing writes the variable from the first test to the last, in this
  function or another one, nor through `arguments`. Otherwise the ladder stays unobservable. A ladder
  written as nested `?:` is refused too.

The cost model does not change: one runtime call at each armed read or first
test, nothing anywhere else, and unarmed functions keep identical bytecode. The
runtime call receives the value after the read finished, so getters, proxies,
exceptions and evaluation order are what the page would have seen. The
`RebJsDispatchReads*` cctests check the records of small guest programs, whose
right answer is known, and the page-visible behavior against an unarmed run.

### Site naming

Static sites are named by artifact ID and the UTF-8 byte offset of the
candidate node (`location.byte_offset`, Oxc `span.start`). V8 knows neither
the artifact nor UTF-8 offsets. An armed site is therefore named by a key both
sides can compute exactly from the same text:

- `source_sha256`: SHA-256 of the script source as V8 compiles it, encoded as
  UTF-16LE code units. The analyzer decodes the artifact as strict UTF-8, reads
  each lone surrogate's three-byte form as that one code unit, and
  removes one leading U+FEFF, because Blink's decoder strips the byte-order
  mark before V8 sees the text. V8 hashes its own `Script::source()` string
  (one-byte strings are widened). This is not the artifact digest, which hashes
  raw bytes; both are recorded.
- `source_length`: the source length in UTF-16 code units.
- `anchor_offset`: UTF-16 code-unit offset in that text of the `switch`
  keyword, of the `[` that opens the computed member called or read, or of the
  variable in an if ladder's first test. The analyzer
  finds the `[` by scanning forward from the end of the member's object span,
  skipping only whitespace, comments, `)` and `?.`; any other character refuses
  the site (`js-dispatch-anchor-unresolved`) rather than guessing.
- `shape`: `switch`, `indexed-call`, `indexed-read` or `compare-chain`.

A site name is `(source_sha256, source_length, anchor_offset, shape)`. Two
scripts with equal text are the same site, by design: a reload compiles a new
V8 `Script` with a new script ID, and the probe must follow it. An artifact
decoded by Blink with a different charset produces a different key and never
binds; that absence is reported, not inferred. Inline scripts and worker
scripts are artifacts since
[compiled-script capture](../../protocol/native-compiled-scripts-v3.md), which
stores the text V8 compiled, so their key needs no charset.

## Bytecode flushing

V8 ages every flushable `SharedFunctionInfo` and flushes its bytecode when the
age reaches `bytecode_old_time` (default 180, counted in seconds; V8 15.7
`flag-definitions.h:2839`, `MarkingVisitorBase::VisitSharedFunctionInfo` and
`IsOld`, `marking-visitor-inl.h:470` and `:558`). V8 15.7 removed the
GC-count alternative (`bytecode_old_age`, `flush_code_based_on_time`) that the
original 15.1 review cited. Old bytecode is visited
weakly, so a `BytecodeArray` still referenced from a live interpreter or
Sparkplug frame stays marked and is not flushed. A running dispatch loop is
therefore never flushed under its own activation.

Arming is not stored in the bytecode. The bytecode generator asks the
per-isolate arming table at generation time. When flushed bytecode is
regenerated it asks again, so:

- arming persists across a flush while the same configuration is active;
- regeneration after arming changed emits the new decision, including plain
  bytecode when the site is no longer armed;
- re-emission is bounded: one regeneration emits at most one runtime call per
  armed anchor in that function (at most 256 per isolate), and each record is
  one dispatch that ran, not a bytecode instance, so repeated flushes cannot
  multiply captured records.

Two caveats are part of the contract. A function that was armed keeps
optimization disabled after a later unarmed regeneration (see
[Tiering](#tiering)); its bytecode is identical to unarmed bytecode. And the
lazy source-position collector (below) regenerates bytecode for an existing
array, so it must never run on armed bytecode.

### Lazy source positions are a regeneration hazard

`Compiler::CollectSourcePositions` (`compiler.cc:2966`) reparses a compiled
function and reruns the bytecode generator only to attach a source-position
table to the existing `BytecodeArray`. The rerun has no `Script`
(`Interpreter::NewSourcePositionCollectionJob` passes a null handle), so it
never arms. If the first compile had armed a site, the table would describe
different bytecode.

The generator therefore arms a function only when that compile records source
positions. Without them it emits plain bytecode and reports the site
`compiled_before_arming`. Every compile of a script that an armed site names
asks for positions: the top-level, `eval`, wrapped-function and streamed
recompile paths set `collect_source_positions` when the source matches, and
`Compiler::Compile` sets it for a lazy function of a script that holds an
armed binding or an armed function. Unarmed scripts keep lazy positions, whose
rerun reproduces their plain bytecode, so the position-table memory falls only
on armed scripts.

## Code cache, compilation cache and streaming

Every path that installs bytecode without running the generator on the main
thread must be closed for an armed script, or the site is silently missed.
Each compile entry that receives source text first asks `RebArmsSource`: it
compares the UTF-16 length with the armed lengths, and hashes the text only
when one matches. A path that already holds a `Script` asks `RebArmedScript`,
which uses the per-epoch binding cache and the armed-function table. Five such
paths exist at the pin:

| Path | Evidence | Decision while `--reb-js-dispatch-capture` is set |
| --- | --- | --- |
| Blink and V8 code cache consumption (`kConsumeCodeCache`, main thread or `BackgroundDeserializeTask`) | `CodeSerializer::Deserialize` and `CodeSerializer::FinishOffThreadDeserialize` | For an armed source the cache is rejected before it is read (`kSourceMismatch` in the reject-reason histogram), so V8 compiles through the generator. Other caches are consumed. The flag is a non-default flag and changes `FlagList::Hash()` (`flags.cc:499`), so a cache produced without it mismatches once and is replaced. |
| Code cache production (`ScriptCompiler::CreateCodeCache`, `CreateCodeCacheForFunction`) | `CodeSerializer::Serialize` already returns null for asm.js | Refused (returns null) for a script that holds an armed binding or an armed function, so armed bytecode is never written to disk. Blink skips a null cache (`v8_code_cache.cc:582`). Other scripts produce caches of plain bytecode. |
| In-memory script, eval and wrapped-function compilation cache, including a partial hit that reuses an existing `Script` and its compiled inner functions | `LookupScript` and `LookupEval` in `compiler.cc` | An armed source skips the lookup and is not put back, so a reload or a repeated `eval` of it compiles fresh. Other sources hit the cache. |
| Script streaming, which compiles top-level and eager functions off-thread before the source string is attached to the `Script` | `Compiler::GetSharedFunctionInfoForStreamedScript` | Streaming starts for every script, because the text is known only when it finishes. For an armed source the off-thread result is released and the script compiles again on the main thread with the task's flags and eager positions. Other streamed scripts finalize as usual. |
| Lazy compile dispatcher and parallel compile tasks | experimental, off by default (`flag-definitions.h:3194`) | Disabled by implication, so all JavaScript bytecode is generated on the main thread, where the arming table lives. |

Screening happens at compile entry, not on cache entries: arming depends only
on the script text and the current arming table, both known before any cache is
consulted, and nearly every script costs one length comparison. The proof stays
simple: no route to installed bytecode for an armed script bypasses the
main-thread `BytecodeGenerator`. A script compiled while unarmed and armed
later holds plain bytecode, which is the late-arming case below, reported per
site; its next compile takes the capture path. The capture cost (no caches, a
discarded streaming result, eager positions, no optimization of armed
functions) falls only on armed scripts, like the Liftoff-only Wasm dispatch
flag falls only on Wasm.

## Lazy compilation, eval, Function and late arming

- Lazy functions compile on first call through `Compiler::Compile`
  (`compiler.cc:3046`) and run the generator on the main thread, so they
  consult the arming table current at that moment.
- `eval` compiles through `Compiler::GetFunctionFromEval` (`compiler.cc:3356`).
  `new Function` builds `(function anonymous(...\n) {\n...\n})` in
  `CreateDynamicFunction` and compiles it through `GetFunctionFromString`
  (`compiler.cc:3608`) into the same path. The V8 `Script` source is that exact
  synthesized string, which is also what the dynamic-JavaScript artifact
  capture receives. Brave's Page Graph hook in `GetFunctionFromEval` runs after
  compilation and does not change it.
- Arming that happens after a function already has bytecode cannot add a call
  to that bytecode. The probe does not patch bytecode in place and does not use
  the debugger's instrumented-bytecode machinery. Instead, when the arming
  table changes, V8 scans the isolate's script list once, hashes only scripts
  whose UTF-16 length equals an armed length, and for each matching script finds
  the innermost `SharedFunctionInfo` containing each armed anchor. If that
  function is compiled and its bytecode was not generated with that anchor
  armed, the site is reported `compiled_before_arming` for that script. The
  scan runs when the configuration arrives: `v8::JsSitesChanged` interrupts a
  running isolate and posts a task to an idle one (V8 patch `0047`). Inner
  functions that are not compiled yet are armed when they compile. The site
  becomes observable after bytecode regeneration or a reload.

## Tiering

Armed sites are a `CallRuntime` bytecode, so every tier that compiles from the
bytecode sees them. Sparkplug compiles `CallRuntime` as a runtime call
(`baseline-compiler.cc:1603`). Rather than relying on Maglev and Turbofan
preserving the call (both would, because the runtime function has side effects
and needs a frame state), armed functions are never optimized: generation
calls `SharedFunctionInfo::DisableOptimization(kNeverOptimize)` for every
function that contains an armed site. That reason is terminal and is honored by
Maglev (`compiler.cc:1353`), Turbofan and tier-up (`tiering-manager.cc:331`,
`compiler.cc:4558`), OSR (`compiler.cc:4489`, `tiering-manager.cc:259`)
and inlining (`shared-function-info-inl.h:455`, `kHasOptimizationDisabled`).

This is required, not only convenient: activation identity is a register in
the armed function's frame, and parent linkage reads that register from
enclosing frames with `UnoptimizedJSFrame::ReadInterpreterRegister`
(`frames.h:1231`), which works for interpreter and Sparkplug frames. An inlined
or optimized armed frame would make that read impossible without deoptimizer
state translation. Only functions that contain an armed site lose optimization
(at most 256 per isolate); their handlers and callers tier normally. This changes
the timing of those functions and is declared, like the Liftoff-only Wasm mode.
Already optimized code is never armed: arming only happens at generation, and
flushing discards optimized code together with the bytecode it was built from.

## Arming scope, expiry and cost

- **Configuration.** The researcher supplies at most 256 sites, the most the
  records' one-byte slot names, in an immutable file for the browser
  lifetime, as with the Wasm guest adapter. The browser validates it and sends
  it with each renderer configuration. The renderer sink owns the active
  configuration generation and expiry, and each thread its per-site ordinals.
- **Per isolate, pulled by V8.** V8 holds a fixed per-isolate copy of the
  armed sites and the embedder epoch. It pulls the epoch from the embedder at
  generation and at each trace, and refreshes the sites when the epoch changes,
  so configuration can change on any thread without V8 calls from that thread.
  Epoch 0 means inactive: disable, expiry or a configuration without sites
  clears the armed table, and new compiles emit plain bytecode.
- **Per realm.** Arming matches script text, not documents. An observation
  is admitted from a live local document, with its frame identity, or from a
  worker or worklet, with its own context and its owner's.
- **Workers.** A worker is one more isolate on its own thread. All V8 state of
  the probe is in the isolate, and the renderer sink's configuration is read
  through atomics, so only two limits kept workers out: patch `0020` installed
  the callbacks on the main thread only, and Blink admitted only a document.
  Patch `0073` removes both. The counts the renderer shared between threads
  moved into each thread, because a shared ordinal cannot say which thread
  lost a record and one thread's gap hid another's. The V8 half is checked by
  `test-reb-js-dispatch-workers`: isolates on their own threads with different
  site files and with the same script, a configuration that changes under
  running workers, a worker terminated inside a dispatch, late arming in idle,
  running and looping workers, isolates that end while a configuration arrives,
  and a code cache from an unarmed isolate.
- **Expiry.** The embedder's admission predicate rechecks session, category,
  generation and expiry before any frame walk or handle. Already armed bytecode
  keeps its call after expiry and returns at that check.
- **Cost when the flag is off.** The generator reads one flag per function and
  emits byte-identical bytecode. No runtime call exists, no cache or streaming
  setting changes. This is tested by comparing bytecode arrays.
- **Cost when the flag is on but a script is unarmed.** That script's bytecode
  is byte-identical. Per function compile the generator compares the script's
  UTF-16 length with at most 256 armed lengths, and hashes a script at most once
  per epoch when a length matches (a fixed cache of recent bindings). Its code
  cache, compilation cache, streaming and lazy source positions work as
  without the flag; only the lazy compile dispatcher stays off.
- **Cost of an armed site.** One runtime call per dispatch and one fixed-size
  record per dispatch. A parent walk runs only for a new activation.

## Activation and parent activation

A function with at least one armed site gets one extra register, the
activation register, initialized to `undefined` like every register. Each
armed site passes it to the runtime call and stores the returned value back.
On the first admitted trace in a frame the runtime allocates an activation ID
from a per-isolate counter that is never reset; a value below the current
epoch's floor is treated as unallocated, so an activation never carries an
ID from a previous configuration. Generators and async functions save and
restore the register with their other registers, so a resumed activation keeps
its ID.

The parent is found once, when the activation ID is allocated. V8 walks at
most 64 JavaScript frames outward from the caller of the armed frame and stops
at the first frame whose function contains a currently armed anchor:

- if that frame's activation register holds an ID of the current epoch, it is
  the parent;
- otherwise (that activation has not dispatched in this configuration yet) the
  parent is unknown and flagged, never taken from a frame further out.

Frames without armed anchors are skipped. Because the walk reads the live
register of a live frame, the parent cannot be a stale or reused frame. A
parent is a call-stack relation at the child's first dispatch: it supports
nesting when the analyzer also proves the sites differ and are interpreter
candidates, and it never proves that a specific outer handler drove the child.
A walk that hits the 64-frame bound is flagged as truncated.

## Bounds and loss

| Bound | Value | When exceeded |
| --- | --- | --- |
| Armed sites per configuration | 256 | file rejected at browser startup, no arming |
| Records per configuration or site | none | every dispatch is recorded with its site's ordinal |
| Frames walked for a parent | 64 | `parent_search_truncated` flag in the record |
| Activation parents retained | the 256 most recent | an older activation's later dispatches carry `parent_unknown`; its first dispatch carries the parent |
| Armed functions | every one whose script lives | entries of collected scripts are dropped; no loss |
| Activation IDs per isolate | 2^30 - 1 | one coalesced `gap` (`native_js_dispatch_ids_exhausted`) per thread and configuration |
| Script bindings cached per epoch | 64 | the oldest is evicted and rehashed on demand; no loss |
| Renderer ring | 8,192 records | existing visible drop counter, and a missing site ordinal if the thread records that site again |

Every refusal of an admitted sample before the ring (emitter rejected,
invalid record) is one coalesced gap per thread, configuration and reason. A
`compiled_before_arming` status is a gap naming the site slot. Nothing copies
arguments, receivers or string contents: a string, symbol, BigInt or object
selector records only its kind, a number records its low 32 bits only when it
is an integer, and a handler records only its script ID and source span.

## Verdict

No blocker. At the pinned sources the probe can be made:

- **disabled by default**: a new flag, off by default, with byte-identical
  bytecode when it is off or when a site is unarmed;
- **bounded**: per-isolate tables sized by the armed sites and live armed
  functions, at most 256 armed sites, at most one runtime call per armed
  anchor per dispatch, a 64-frame parent walk only for a new activation, and
  fixed-size work per record;
- **loss-visible**: every path that would install bytecode for an armed
  script without the generator is closed in capture mode, late arming is
  reported per script and site, and every refusal, ID exhaustion and queue loss
  is a gap, counter or missing ordinal.

The conditions above are part of the design. A change that lets an armed
script reach code caching, a streamed result, the compilation cache or lazy
source positions, arms bytecode compiled without positions, or allows
optimizing an armed function, reopens this review.

## Implementation map

| Layer | Change |
| --- | --- |
| V8 | patch `v8/0010`: flag and implications, arming table and SHA-256 binding, generator emission for the two shapes, `Runtime_RebTraceJsDispatch`, cache refusal, cctests; patch `v8/0024` scopes the cache, streaming and position settings to armed scripts; patch `v8/0034` adds the indexed read and compare chain shapes and their cctests; patch `v8/0040` adds only the worker isolate cctests; patch `v8/0047` has every isolate report late sites when a configuration arrives |
| Chromium | patch `chromium/0020`: install the V8 callbacks in `V8Initializer`, admit live local documents; patch `chromium/0073`: install them in every isolate, admit workers and worklets through `renderer/native_js_dispatch_blink.h` |
| Overlay | wire header, site-file parsing, renderer ordinals and gaps, Mojo configuration, browser forwarding |
| Protocol and analyzer | event `js_dispatch_observation`, C++/Rust/JavaScript validators, site-scoped JavaScript observed claims, JavaScript nesting through the parent activation, arming export |

Acceptance needs ordered replay on the pinned sources, the V8 cctests in
`tools/check-native-v8-runtime.py`, renderer ordinal, expiry and queue-loss
checks, bytecode identity for unarmed code, and the flush, re-arm and
code-cache cases decided here. The cctests (`test-api/RebNativeJsDispatch*`)
cover disabled and unarmed bytecode identity, selector kinds, handler spans,
`eval` and `new Function`, late arming, flush and re-arm, the armed-only
compile path (code cache, compilation cache, positions and streaming),
Sparkplug and disabled optimization, parent activation across many armed
functions and activations, and admission and the site limit; the
native-v8-runtime CI job compiles and runs them. The renderer ordinals,
expiry and loss gaps run in `tools/check-native-probe-admission.sh`.
A rebuilt Brave run on the owned two-level fixture
(`tools/fixtures/native-js-dispatch/two-level-vm.js`) is the remaining live
acceptance layer.
