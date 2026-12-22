# VM dispatch classification v1

The [schema](vm-dispatch-classification-v1.schema.json) owns the
`dispatch_classification` object. VM detector producer `1.6.0` and later write
it to every analyzed result as `frontend.dispatch_classification` in
[`vm-analysis-v1`](vm-analysis-v1.schema.json). Opcode workspace producer
`2.9.0` and later copy it onto the matching workspace in
[`vm-opcode-workspace-v2`](vm-opcode-workspace-v2.md). Both embed the same
definition. A Rust test fails if a copy, including the OpenAPI components,
drifts from the standalone schema.

This contract lands as one unit with the commits that introduce and then
correct it (526178a, 7258370, f4092e3 and their follow-ups). No document was
released against an earlier draft, so it keeps version 1; do not treat any of
those commits alone as a released contract. The static-shape commits that add
the `aliased call` instruction, `selector.through_helper` and the threaded
interpreter-candidate rule belong to the same unreleased unit: release tags
up to v0.3.2 predate the schema. So does `location.anchor_offset`, the native
JavaScript dispatch probe anchor. VM detector producer 1.10.0 and workspace
producer 2.17.0 write them; documents from the earlier drafts lack the fields
and are not accepted. VM detector producer 1.17.0 adds the optional
`selector.ladder_left_out`, and 1.18.0 the optional
`selector.arming_withheld`; documents without them stay valid.

## Why it exists

Static VM analysis used to treat every dispatcher as a bytecode interpreter
with a cursor. A one-shot router, a compiled `match`, or a control-flow
flattened state machine was either missed or reported as a guest ISA. This
record answers three structural questions about every dispatch site before any
opcode or decode logic runs.

| Field | Values | Question |
| --- | --- | --- |
| `dispatch_kind` | `switch_on_value`, `handler_table`, `compare_chain`, `export_per_role`, `threaded`, `unknown` | How does control pick the next handler? |
| `selector_source` | `cursor_index`, `cursor_pointer`, `frame_slot`, `call_argument`, `handler_address`, `constant`, `unknown` | Where is the selector value produced? |
| `repeats` | `loop`, `once`, `unknown` | Is the selector re-derived each loop iteration from advanced state, or does the dispatch fire once per call? |

`role` is derived from those three fields plus two recorded refinements,
`buffer_kind` and `selector.through_lookup`. Consumers recompute it and reject
a document whose role disagrees. A third refinement,
`selector.through_helper`, records that the selector is the value a
statically bound helper call returns; it is evidence, not a role input.

- `interpreter-candidate`: `repeats=loop` with `cursor_index`,
  `cursor_pointer` or `frame_slot`, on `switch_on_value`, `handler_table`,
  `compare_chain` or `threaded`, except a cursor loop over text or call
  arguments (`buffer_kind` `string` or `arguments`), whose cases are
  characters or argument values, and a switch or ladder whose selector is a
  second-level lookup (`through_lookup`, such as `types[q[head++]]`), which is
  a walk, and except a JavaScript if ladder that records
  `selector.ladder_left_out` ([below](#if-ladders)). A handler table, threaded or not, reads its handler through one
  lookup by design, so `through_lookup` does not demote it. A threaded site
  qualifies when each step fetches its next-handler index at an advancing
  cursor.
- `multiplexer`: `repeats=once` with `call_argument` on `switch_on_value`,
  `handler_table` or `compare_chain`. One call routes to one function. Its arms
  or constants are routing labels.
- `other`: everything else, including chains of handler addresses, flattened
  state machines and ordinary compiled branching.

`confidence` is always `structural`, never `observed`. Classification is
analyzer interpretation of stored artifact bytes. It never rewrites captured
evidence, never raises a VM tier and does not feed the structural score.

## What the classifier recognizes

WebAssembly, per function body:

- `br_table` is `switch_on_value`. `call_indirect` is `handler_table`, or
  `threaded` when its table index is the result of an earlier indirect call
  or it closes a threaded cycle.
  `return_call_indirect` is `threaded`.
- A threaded chain (`h = call_indirect(h)` in a loop) takes a cursor source
  when every defined function of the call's type placed in the table returns
  a fetch at a global or frame-slot position it advances itself, or only
  constants (a halt handler), and at least one fetches. The selector repeats
  when a loop encloses the call. Otherwise its source stays
  `handler_address`. Every such function of a table of any size is checked.
  VM detectors before 1.14.0 counted a table of more than 1,000,000 placed
  slots, or with more than 1024 such functions, as a
  `classification-trace-limit` unknown.
- A threaded cycle is a function placed in a table that dispatches that
  table again with a cursor fetch that outlives the call (a global or a
  frame slot it advances), as a `return_call_indirect` or a `call_indirect`.
  Its loop is the function body. Membership alone is not threading: a
  compiled module places every address-taken function in one table. A tail
  call leaves its function, so outside a cycle a `return_call_indirect` is
  `once` even inside a loop.
- An equality ladder (`local.get; i32.const C; i32.eq; if` or `br_if`, also
  `i32.ne` and `i32.eqz`) on one subject with at least three distinct constants
  is `compare_chain`.
- A module with no other site and at least two exported functions gets one
  module-level `export_per_role` record.

The selector is traced through a symbolic operand stack. Validator arity from
`wasmparser` keeps unmodeled operators from wiping it. In a function that does
not validate, an operator without arity, including a call, drops the stack to
unknown; its operands never become the selector.

- A load through `base + index` with an arithmetically advanced index
  (`pc = pc ± n`, through masks or width casts) is `cursor_index`; through one
  advanced pointer it is `cursor_pointer`. A linked-list step, a reload or a
  call result is not an advance. A global the function advances
  (`global.set g (global.get g + n)`), read directly or copied into a local,
  is a cursor too; it persists across calls.
- A call to a function of the module whose result is a fetch at a position
  that function advances itself, a global or a frame slot it stores back
  advanced, takes that fetch's source and sets `through_helper`. A loop
  enclosing the call repeats the selector. A cursor held only in the callee's
  locals starts fresh on every call and does not count, and a second-level
  lookup is a walk. Only callees of functions with dispatch sites are
  summarized, once each in index order and under the same meter; a helper's
  own helper calls are not followed.
- A table read at an index nothing advances is a lookup, not a cursor. It takes
  the source of its index: `call_argument` when every index is an unwritten
  argument, `unknown` when one comes from a call, as in a worklist drained by
  `pop()`. An index that was itself loaded at a cursor keeps the cursor source
  and sets `through_lookup`.
- A position reloaded from a fixed slot of a stable base (`pc = frame[k]`)
  before the fetch, or a selector read from such a slot, is `frame_slot`.
- A scaled memory lookup (`table[op * 4]`) is traced to its index, so a
  handler-pointer or remap table inherits the source of the opcode.
- A parameter is `call_argument`. Normalizing it in place (`key = key & 255`)
  keeps that source, and a constant default written outside any loop (a bounds
  guard) does not replace it. Constant writes inside a loop make it the seed of
  a flattened state machine instead, which is `constant`.

Every write that can reach the selector is a separate alternative. A rotated
loop, which fetches the first opcode before the loop and the next at its latch,
is therefore an interpreter candidate through the latch fetch. The site takes
the alternative that a loop re-derives with a cursor-like selector, then any
loop-derived one, then the strongest source.

`repeats=loop` needs the producing load or write inside the enclosing loop and
the loop to advance the state the selector comes from. A cursor local must be
advanced in the loop. A frame slot must be stored back in the loop as
arithmetic over its own prior value (`pc + n`). A constant state write or a
linked-list step does not count. A site outside every loop is `once`. A site in
a loop whose selector the loop does not advance is `unknown`.

Local traces are memoized with what computing them fresh costs: the steps
they consume and how many levels below their own depth they reach. A memo hit
charges both, so a site that reaches a memoized trace near the depth or step
bound is limited exactly as if it had traced it itself, and a site's
classification never depends on the order sites are queried. A trace the step
budget cut short is kept with its consumed steps as a lower bound: a query that
cannot afford them is limited at once, any other recomputes. A trace cut by a
cycle through its own writes or by the depth bound is never kept.

Constant and handler-address alternatives that differ only in where they were
written merge per enclosing loop, so a run of constant writes before a loop
cannot crowd out the loop's own fetch. Every write of a local is examined,
charged as a trace step; there is no silent prefix.

JavaScript is parsed once per artifact with pinned Oxc crates. Script mode is
tried first, then module mode on failure. The successful AST and Oxc semantic
scope graph supply both classification and table-binding proofs. AST spans are
original UTF-8 byte offsets; comments, regex literals, templates, automatic
semicolon insertion and Unicode names do not require text-based guessing.

- `switch (selector)` is `switch_on_value`; computed member calls, including
  `.call` and `.apply`, are `handler_table`. A call through a temporary bound
  once, in the calling function, to an indexed table read
  (`const h = t[op]; h(s)` or `h.call(...)`) is also `handler_table`, with
  instruction `aliased call` and selector `op`. A temporary read outside the
  loop that calls it is fetched once, so the site does not repeat.
- Equality tests on one resolved symbol with at least three distinct integer
  constants are `compare_chain`. `h = h(...)` is `threaded`.
- A self call `h = h(s)` ties to a table when `h` is a variable, not a
  parameter, every other write of which reads that one table
  (`h = ops[code[pc++]]`) or is a literal (`h = null`). A compound write,
  or a write that is neither an assignment nor an initializer (destructuring,
  a `for (h of ...)` head, an Annex B function), leaves it untied. Each such write and each value a function of the table returns is
  then one alternative; a table read contributes its index. Inside a handler,
  a parameter stands for the self call's argument, and a read repeats when
  the self call does. An untied self call is a `handler_address` chain.
- A dispatch of a table outside any loop of its own function, from a
  function stored in that table (`return ops[code[pc++]](s)`) or from a helper
  such a function calls (a shared `next()`), is `threaded`: a cycle whose loop
  is the table literal. A cursor that a handler or the helper advances in that
  cycle makes it repeat. A dispatch inside a loop stays driven by that loop,
  so a handler that re-enters the interpreter loop is not a cycle.
- Indexed reads and byte/string accessors are cursor reads when the bound
  index advances in the loop. A numerically initialized cursor also qualifies
  when assigned a new position. Writes in functions stored in the dispatched
  table count, including `pc++`, `pc += k` and `pc = code.length`. A switch arm
  dispatching that table shares this evidence.
- Calls to statically bound helpers propagate an invoking loop for at most 16
  edges. This recognizes a loop calling a `step()` helper without repeatedly
  traversing function bodies. A helper is an unreassigned function
  declaration, a variable bound once to a function or arrow, or a `this.m()`
  method defined once in the class body or object literal of the calling
  method. A name also written as a member anywhere, a computed `this` write,
  a class field or accessor of that name, or a subclass that could override
  it resolves nothing; an arrow property's `this` is never the object.
- A helper call's returned values are followed, each return one alternative,
  through at most 4 nested helper calls, setting `through_helper`. Inside a
  followed call a parameter stands for its argument, so a helper returning
  `code[pc]` is a cursor read when the loop advances the `pc` it passes. A
  member reached through a parameter (`state.pc`) is shared with the caller,
  so the helper's own `state.pc++` advances it; a write to a plain parameter
  changes only the helper's copy. A read inside a followed helper repeats when
  the outermost followed call is in the loop.
- Object positions are `frame_slot`; a repeating frame slot requires an
  arithmetic advance. A worklist index assigned from `queue.pop()` is unknown.
- In-place parameter coercions preserve `call_argument`. Definitions and writes
  are keyed by semantic symbols, never spelling alone.
- String labels, string accessors, string bindings and `arguments` buffers
  suppress interpreter roles. Array and typed-array initializers remain
  explicit buffer refinements. A second lookup retains `through_lookup`.

Each AST node and scope is indexed once, inheriting its function and loop from
its parent. No function body is copied or rescanned for each enclosing function.
Unmodified Oxc 0.155.0 resolves references against its completed bindings. A
linear prepass bounds its ancestor walks before semantic analysis; no vendored
resolver or alternate binding rules are used.

Outside these structural rules, selectors stay `unknown`. A parse or semantic
error produces one counted `parse-failed` artifact omission and no site or table
proof. The artifact's classification is unknown, not a guessed interpretation of
a partial AST; recovered claims are withheld with that reason.

## If ladders

Ordinary JavaScript that walks an array and tests each value
(`const o = statuses[i]; if (o === 200) ... else if (o === 404) ...`) has the
same form as an interpreter. An armed ladder records the value it tests on
every pass, so for such code that would record page data as opcodes. A ladder
that would otherwise be a candidate therefore stays one only if its value is an
indexed or accessor read, no scanner sign is present, and something other than
a plain step moves the read position. In order:

1. **Scanner sign** (`js-dispatch-ladder-scans-ahead`). The loop compares an
   element of the same buffer with a number or string literal, or an `if`,
   conditional or inner loop test reads one. The dispatch loop's own test does
   not count, so `while (code[pc] !== 0)` is allowed, and neither does the
   fetch `(o = code[pc++]) === 1`.
2. **Jump.** Some write of the position in the loop is not `++`, `--`,
   `+= n`, `-= n` or `p = p ± n` with a literal `n`, and is not in the loop's
   own `for` initializer or update: `pc = code[pc]`, `pc = 0`, `pc += length`.
3. **A branch moves it.** A branch chosen by the ladder's tests, or a
   statically bound helper it calls, writes the position, and either the
   position is also stepped outside the branches (`o = code[pc++]` or a `for`
   update, then `pc += 1` in a branch) or a branch also reads the buffer
   (`code[pc + 1]` then `pc += 2`). Branches that only repeat the loop's one
   step, as in `if (o === 1) { a++; i++; } else { i++; }`, do not count.

In all three, a `this` member read or written by a method that a branch calls
counts as the same member, so a class VM whose jump lives in `jump()` is
found.

With neither 2 nor 3 the reason is `js-dispatch-ladder-walks-in-order`.
`js-dispatch-ladder-position-unknown` means the value is not such a read (a
state counter in an object member, say) or the check reached the 4096-step
bound, which also adds `classification-trace-limit`. A left-out site has
`role: other`, keeps its `anchor_offset`, and is listed with the reason in the
workspace's `js_dispatch_arming.refused`. Nothing arms it by default.

**Tokenizers and parsers are left out, on purpose.** They are the nearest
thing to an interpreter in ordinary code, and what they test is the page's
text. A tokenizer that looks at neighbouring characters or loops while the
current one is a digit or a space has the scanner sign, whatever it does to
its position. The cost is that an interpreter which compares an operand with a
literal in the same buffer is left out too, and says so.

The rule reads shape, not meaning, so it is wrong in both directions.

Left out although they interpret:

- fixed-width instructions whose operands are read by offset from the loop's
  own counter (`for (...; i += 2) { const o = code[i], a = code[i + 1]; ... }`);
- no operands and no jumps, such as a byte-code of pure stack operations;
- operand reads or jumps through calls that do not resolve statically
  (`ops.jump()`), or a jump in a helper through a member of its own parameter;
- an instruction word decoded from `for (const word of program)`, an opcode
  passed to the ladder as an argument, or a position in an array slot
  (`frame[0]`): these were never candidates and carry no reason.

Still candidates although ordinary:

- a parser that takes values out of its buffer by moving the position, with
  no test of a neighbouring element (`field += s[++i]`, or a length-prefixed
  record reader such as `size = bytes[i++]; i += size`);
- a key and value pair reader whose branches read the value with `items[i++]`;
- a loop that advances by a variable stride in its body, or restarts its
  position (`i = next`);
- a test of a buffer element through a temporary or a call outside any `if`
  or inner loop test is not a scanner sign.

## Switches over a buffer

A `switch` on the same ordinary loop has the same form. Arming it would record
the switched value on every pass, so the three checks above also run on a
`switch` candidate, with its cases as the branches. It differs from a ladder in
what happens next: it **stays an interpreter candidate**, records
`selector.arming_withheld`, and is not in the arming export. Its reason is
`js-dispatch-switch-walks-in-order`, `js-dispatch-switch-scans-ahead` or, past
the step bound or the artifact's work bound,
`js-dispatch-switch-position-unknown`. A switch whose value is not an indexed
read (a state member such as `s.state`) is not an array walk and is armed as
before.

It stays a candidate because a fixed-width interpreter with no operands and no
jumps has exactly this form, and the source does not say which of the two it
is. The workspace's `js_dispatch_arming.refused` row carries the site-file
entry in `site`, so a researcher who knows the loop is an interpreter can arm
it by hand: add the entry to the `sites` of the exported file, or, when there is
no file, save `{"sites":[<site>],"version":1}` in compact form.

The checks read each loop once, however many sites share it.

The same limits as for ladders apply. A tokenizer that moves its position by a
jump or an operand read is still armed, and an interpreter that tests a
neighbouring element of its own code is withheld.

## Record evidence

Every site carries the artifact ID, `location` (Wasm function index and code
entry offset, or JavaScript line, column and region start), the byte offset and
size of the dispatch instruction or first comparison, the probe anchor, a bounded `selector`
rendering of the instructions or source expression that produced the
selector, the offset of the closest producing write or load (inside the
helper for a helper fetch, inside the handler for a threaded fetch), whether
a lookup or a helper produced it, the arm or comparison count, and the loop
range.

`location.anchor_offset` is where the
[native JavaScript dispatch probe](native-js-dispatch-v1.md) anchors the site,
as an artifact byte offset: the `switch` keyword (equal to `byte_offset`),
the `[` that opens the callee's computed member of an `indexed call`, including
the receiver member of `t[k].call(...)` and `t[k].apply(...)`, the `[` of the
read an `aliased call`'s temporary holds, or the variable in the first test of
an `if ladder`. V8 records the same positions for `SwitchStatement`, a keyed
`Property` and a variable, so the anchor, not the call's start, names one site
exactly even when two calls start at the same byte. The Oxc worker finds the `[`
from the AST: it scans forward from the
end of the member's object, skipping only whitespace, comments, `)` and `?.`,
and leaves the anchor null if anything else precedes the bracket.

A `self call` has one anchor for every read that can supply its next handler,
so its `anchor_offset` is null and `location.read_anchor_offsets` lists the `[`
of each, in source order. The list is present only when every such read is
known; the [probe review](../docs/product/native-js-dispatch-v1.md#handlers-picked-before-the-call)
has the rule, and the one for if ladders. An aliased or indexed call whose read
already anchors another site has a null anchor.

`anchor_offset` is also null for WebAssembly, for optional-chain calls
(`t?.[k]()`, `t[k]?.()`), which the probe does not instrument, and for if
ladders whose first test does not stand for the chain. VM detector producers
before 1.16.0 left it null for every aliased call and if ladder and had no
`read_anchor_offsets`. A missing anchor never changes the role; it only means
the site cannot be armed.

`call_indirect` sites keep `table`: table index, type index, and the real table
slots whose function signature equals the call type, scanned once per table
and type. Slots come from element segments placed at their evaluated offsets,
evaluating defined globals through earlier globals. An offset that reads an
imported global, directly or through a defined global, is relative: it fills no concrete slot and invalidates earlier slots in that
table that it could overwrite. Later concrete segments establish their slots again. A segment ending past the table's declared minimum is out of range
and fills no slot. Instantiation applies active segments in order and traps at
the first that does not fit, so every later active segment is `unreached` and
fills no slot either; earlier placements only matter for an imported table,
which keeps them. A `ref.null` item empties its slot; any other non-`ref.func`
item stores a reference whose function is unknown, so it never matches a type
and never erases knowledge silently. `matching_slot_count` counts every
matching slot and `matching_slots` lists the first 32. Every site with the
same table and type shares that one set, so listing it whole on each site would
grow the document with sites times slots. Instead, since VM detector 1.15.0,
`indirect_tables` lists each table and type that a listed site uses once, in
ascending order, with the same counts and every matching slot in ascending
order; a site's `matching_slots` is the first 32 of that list. Earlier
documents have no `indirect_tables`. VM detectors before 1.14.0 did not expand
a table of more than 1,000,000 placed slots. Documents from both stay valid.

`populated_slot_count` is the corrected count of placed slots. It is not a
ranking input: the detector's Wasm ranking keeps its own element fanout, which
sums segment entries, so classification never moves a tier or score. A ranking
change needs its own ranking version.

The object lists every classified site, in byte order, and `site_count`,
`role_counts` and `kind_counts` cover them all. `omitted_site_count` is always
0. Producers before VM detector 1.13.0 listed at most 256 sites, interpreter
candidates and multiplexers before other sites and stronger sites first within
a role, and counted the classified sites they did not list there.

## Work bounds

Every site of an artifact of any size is classified. Each selector query has
a fixed step budget, so a site's work is constant and classification stays
linear in the sites found; there is no per-artifact work, memory or site
budget. Producers before VM detector 1.12.0 stopped at one billion work units,
128 MiB of retained index and trace memory, 4096 JavaScript sites, an 8 MiB
JavaScript source and one million symbolic nodes per Wasm function.

One meter per artifact still counts all classifier work, JavaScript and Wasm,
with conservative admission charges and explicit query charges for: parser
admission, AST/scope indexing, selector queries, Wasm table parsing and
type-matching slot scans, symbolic simulation per operator, `repeats` and
slot-advance walks, buffer scans and every trace step, and the bytes the index
and symbolic traces retain. A caller may give it a budget; reaching one stops
classification with a counted omission. A memo hit charges the lookup and the
copy it returns, never the work it saved.

Wasm classification holds one function's symbolic facts at a time. A first
pass simulates each function and keeps a summary: its fetch summary, whether
it only returns constants, its direct callees and its indirect call types.
Table reachability and threaded chains are resolved from the summaries, then
a second pass simulates each function with sites again and classifies them.
Sites keep the module-wide order of dispatch strength, function and offset.

Each walk that many sites share is done once. A boundary sweep indexes the
innermost loop and a fixed 32-level ancestor index finds the closest loop
satisfying a monotone containment/advance predicate without materializing a
nesting chain. Store-back offsets are indexed once per slot and carrier.
Element placement uses compact slot vectors and stable four-pass radix sorting,
retaining the last segment assignment at each slot. Active functions and segment
membership are indexed by table during parsing, and canonical signature groups
share matching-slot lists across all indirect sites.

Producer 1.8.0 and workspace producer 2.11.0 share the same meter through
classification, semantic claim resolution and workspace table extraction. Vector
capacities, table layouts, matching lists and symbolic indexes reserve their
retained bytes before growing. Temporary JavaScript parser/semantic storage has
a separate allocation ceiling, with actual peak telemetry on the same meter. Wasm constant-expression
operand stacks reserve capacity before each growth, including global initializers. Exhaustion in
the downstream pass is also recorded on the analysis and any returned workspace.
A scaling test runs this analysis-to-workspace path, including deep nested
loops, many element tables, scope noise and dense punctuation. It is distinct
from process RSS, which also includes unchanged recovery, artifact storage,
serialization, the runtime and allocator overhead.

Each selector query also has a logical step budget of 4096 steps, replayed on
memo hits so a site's result never depends on query order. It is a semantic
bound, not a work charge.

JavaScript sources of any size are parsed whole, up to the 4 GiB Oxc
addresses with 32-bit offsets. Parser admission pre-charges 64 work
units per byte; pipe transfer adds two units per source byte and one per reply byte. The unmodified Oxc parser
and semantic builder run by re-executing the calling binary (`current_exe`) in
an internal worker mode. The CLI, backend, API executable and Cargo test harnesses
share the same entry point; there is no sibling discovery or version-skew path. Its allocator checks every allocation, reallocation overlap and
32 bytes of per-allocation overhead against the machine ceiling: physical
memory less a reserve for the rest of the system. A refusal says the machine
cannot hold the parse, never that the source was judged too large. No
worst-case arena is reserved. The arena, semantic vectors,
classifier indexes and serialized reply all count; the measured peak returns to
the artifact meter. On refusal the allocator writes fixed-size telemetry and
exits the disposable worker before calling the system allocator. It never
unwinds inside GlobalAlloc. The caller records an omission and withholds proof.
An operational failure instead produces `analysis-worker-failed` with one counted
artifact and a `timeout`, `crash`, `spawn` or `protocol` detail. No analysis,
workspace or host-link document is persisted, and the backend never caches that
failure. The CLI exits nonzero; the API returns HTTP 503 with
`dependency_unavailable`, the counted reason, and a retry instruction. The next
request retries unchanged inputs. A successful earlier document remains intact.
The wall-clock deadline is only a hang backstop: five minutes plus one minute per
started MiB, far past any real parse. The analysis is shared by every reader of
one store, so no single request cancels it, and a parser that never returns
must still end. The allocation ceiling still owns resource refusal. The worker starts with an empty environment (only
test-entry flags in libtest), closes descriptors beyond its three pipes, and
refuses startup if its network containment cannot be installed. macOS also denies
file reads and writes after startup; Linux denies network socket operations.
Source and compact results travel through bounded anonymous pipes, never disk.
Only compact site/proof records return to the caller. Reserved 32 MiB recursive stacks
(64 MiB for deep syntax) are not charged as retained heap. Peak RSS includes
resident stack pages, allocator slack, both processes and unchanged recovery;
an 18 MB bundle beside a 29 MB module with 840,000 dispatch sites classifies in
about 9 s at 560 MB peak RSS on a local workstation.

An iterative lexical guard refuses more than 8192 nested delimiters or operators
in one expression. Delimiter scopes and sibling expression boundaries reset the
local expression counter; object properties and switch arms never accumulate. Strings, template text, comments and regexp bodies are atomic
for this guard; template substitutions re-enter syntax. It shares the VM
detector's lexer, which reads a slash as division after an operand (a name,
literal, `)`, `]`, an object literal's `}` or a postfix `++`/`--`) and as a
literal elsewhere. Literal bytes never count as nesting, except that a literal
read where valid code may divide instead (after a block-like `}`, or after
`await` or `yield`, which are identifiers in scripts) also counts its
delimiters and operators, so either reading stays inside the reserved stack. This admission pass cannot create claims; Oxc owns syntax and binding. A linear AST prepass bounds hoisting by intervening block scopes
times binding-pattern bytes (at most twice source bytes). It also pre-charges
twice the sum of AST node depths, an upper bound on scope-resolution and syntax
ancestor walks, plus redeclaration and private-name suggestion work. Semantic
admission allows at most 128 units per source byte and draws those units from
the remaining artifact work budget. Normal code with depth well below 100 stays
admissible; pathological scope chains are counted refusals. Tests require those
refusals while retaining linear scaling assertions for other generated shapes.
All resource refusals remain distinct from syntax failures.

JavaScript sites are scheduled artifact-wide in structural strength order:
first a cursor fetch bounded by that same buffer's length, then other
loop-enclosed fetches, before the 4096-site artifact bound. Every Wasm function
is simulated, then sites are classified module-wide in strength order.

- When the meter is exhausted, classification stops. Every site found but not
  classified is counted as `classification-work-limit` with `omitted_records`,
  including exhaustion partway through a site: the incomplete record is omitted,
  not emitted as a literal unknown site. The detail counts artifacts or
  functions never examined. The
  opcode-claim gate reports such a site as not classified because of the work
  limit, never as "not a cursor-advancing loop".
- A site whose trace hit the depth, per-query step or alternatives bound, or
  whose Wasm function ran out of symbolic nodes, is classified `unknown` and
  counted as `classification-trace-limit`. A bound never yields a confident
  different source, and no bound cuts a list of writes or stores silently.
- JavaScript parser admission refusal is a counted `classification-work-limit`.
  A module whose sections do not decode adds `classification-unavailable`.
- `parse-failed` counts syntax or semantic failures. `analysis-worker-failed`
  counts retryable execution failures. `handler-binding-unproven` counts numeric
  function entries without a unique static binding. `classification-region-limit` counts bounded
  region omissions. All producer reasons are accepted by every embedded schema
  and the real UI validator and displayed as inert text.

## Downstream use

Only `interpreter-candidate` sites can carry guest-opcode claims. The
classification is never an input to handler recovery, tier or score:

- JavaScript handler recovery is unchanged; it alone decides the tier and the
  score. The opcode-claim gate is a pure post-filter on what recovery returns:
  it removes claims and never adds one.
- A recovered `switch` case survives only when that switch is an
  interpreter-candidate site. A recovered table entry (`t[3] = function`, an
  object map, or a function element of an array literal) survives only when
  the region dispatches through that table, as
  `t[selector](...)` or `t[selector].call(...)`, including from a nested
  function of the region, through an `aliased call`, from the table's own
  handlers or through a self call tied to it, at an interpreter-candidate
  site. A table with no such site is withheld as unclassified.
- A dispatched table is followed through aliases bound once (`var t = ops`,
  `var a = ops, t = a`), by Oxc symbol, for at most 8 links. Each link needs
  exactly one static write; a second write, a parameter or an ambiguous
  `with` scope ends the chain at that alias, which binds no table literal.
  A shadowing declaration is a different symbol and never reaches the outer
  table.
- A table ties only to references resolving to its declaration's Oxc symbol,
  with exactly one static write (initializer or assignment). A
  declaration without an initializer followed by its only assignment qualifies.
  Block `let`/`const`, hoisting, Annex B, catch parameters, named functions,
  parameter defaults, classes and shorthand use Oxc's semantic rules. Unresolved
  globals and implicit non-arrow `arguments` have no provable table symbol.
  `with` in an enclosing scope makes static name resolution ambiguous. A failed/incomplete analysis
  always withholds claims.
  An Annex B block function's implicit replacement of an existing `var` table
  also counts as a write, although it has no ordinary reference-write AST node.
- An array entry's opcode is its AST position, counting holes, and a recovered
  handler index must equal it. Elements after a spread have no static position
  and no proof. A table whose entries are written through a computed member
  (`t[k] = f`, `delete t[k]`, destructuring) or reordered in place (`splice`,
  `shift`, `unshift`, `reverse`, `sort`, `copyWithin`, `fill`) is unproven:
  an entry's position no longer names its handler.
- `obj.ops` requires the same resolved receiver symbol and static, non-computed
  property name, with a single static write to that key. Distinct receivers are
  independent; private `#ops` never matches ordinary `ops`. `this.ops` requires
  initialization and dispatch in the same function, with exactly one static
  assignment in that function's own `this` scope and no other static write to
  that key through `this` in it.
- Operand-width guesses and owned-effect reachability use only surviving
  handlers. Exact AST case/property spans connect proof records to unchanged
  recovery; workspace extraction never parses the artifact a second time.
- The gate reads the roles of every classified site from the same metered
  classification run that produced the analysis, never the listed document
  and never a second classification pass.
- When the gate removes handlers, the workspace records `handler-withheld`
  with their count instead of `handler-unavailable`, and the tier stays what
  recovery decided. A differential test runs every owned input with and
  without the gate and requires equal tier and score.
- A Wasm `br_table` arm keeps its physical selector, but a dispatch sample
  promotes it to `guest-opcode-isa` only at an interpreter candidate.
- A multiplexer is shown as `router, no guest opcodes claimed`.

## Limits and known gaps

Claims describe the statically bound table. Runtime replacement through `eval`
or `Function`, Proxy or reflection, global-object writes, sloppy `arguments`
aliasing, and conditional or never-executed initialization are not modeled.
Runtime evidence from native guest capture is the authority for what actually
executes. Opcode workspace producer 2.12.0 records that evidence as separate
`observed_claims` at interpreter-candidate sites, including sites whose static
claims are withheld or absent, and states where they disagree with static
claims; see [observed claims](vm-opcode-workspace-v2.md#observed-claims-and-nested-guests).
Producer 2.14.0 adds claims from native `call_indirect` observations, so a
threaded or handler-table site whose table is filled at run time names the
callee each observed slot ran. Producer 2.17.0 adds exact JavaScript sites
from native JavaScript dispatch records joined by probe anchor.
Observed claims never feed this classification, the claim gate or a tier.

- A byte-cursor loop over text, such as a format-string or tokenizer loop, is
  structurally an interpreter candidate. `buffer_kind` flags JavaScript string
  buffers; Wasm has no equivalent signal.
- A helper is resolved only by static binding. Methods reached other than
  through `this` in their own class or object literal, `call`, `apply` and
  `bind`, and callees chosen at run time are not followed. A helper invoked
  from several loops propagates the first of them. A Wasm helper that reads
  at a cursor passed as its argument, so the caller advances it, is not
  summarized.
- A threaded program counter carried as a handler argument and passed on
  advanced (`return ops[code[pc]](s, pc + 1)`, or a Wasm handler forwarding
  `pc + 1`) is not followed; only a cursor that outlives the call, a closure
  variable, a shared member, a global or a frame slot, repeats a threaded
  site. A Wasm handler that dispatches through a shared helper function is
  not a cycle, and a self call through a member (`s.h = s.h(s)`) ties no
  table.
- The JavaScript pattern scorer reads only a region's own text. A threaded
  interpreter whose every bytecode read is inside a nested handler or helper
  scores no indexed bytecode read, so it can stay a `candidate` without a
  workspace even when its sites are interpreter candidates.
- Without flow order, an argument that is unconditionally overwritten before
  dispatch still counts as a reaching `call_argument` alternative.
- On the pinned public QuickJS debug build, 13 of 384 sites are interpreter
  candidates, including the opcode dispatch at function 414; 7 sites are
  trace-limited unknowns, among them byte-cursor format-string parsers.
- A temporary written more than once, other than a tied self call, an alias
  chain longer than 8 links, and a temporary read in another function supply
  no opcode claims.
- Structural scheduling is not semantic proof. More than 4096 equally strong
  sites in one artifact can still omit a later interpreter. The omitted site count
  is explicit; neither strength ordering nor withholding changes VM ranking.
- The declared minimum is a lower bound for an imported table, so an imported
  table's out-of-range segment may still fit at instantiation. It is reported,
  not placed.

Fixtures and their expected classifications are in
[`tools/fixtures/dispatch-shapes`](../tools/fixtures/dispatch-shapes/README.md).
