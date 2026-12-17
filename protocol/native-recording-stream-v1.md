# Native recording stream, version 1

A recording stream says what one V8 isolate's thread executed, in order, with
nothing dropped. A reader that has the stream can rebuild the exact sequence of
JavaScript bytecodes and Wasm instructions, and knows which scripts, modules,
events and outside inputs belong to each point of it.

Streams exist only in a session started with `complete_recording`
(`--reb-complete-recording`, off by default), in a browser whose V8 runs with
`--js-flags=--reb-recording`. Every other session has none and pays nothing.
The mode is for owned or explicitly authorized targets
([SAFETY.md](../SAFETY.md)). The page runs much slower, and its threads may wait
for the writer instead of losing words.

| Part | Where |
| --- | --- |
| V8 side: words, records and the sink interface | V8 patch `0028-record-one-stream-per-isolate` (`include/v8-native-recording.h`, `src/execution/reb-recorder.h`) |
| Writer check: killed after every store, ended at every word | `tools/check-native-recorder.sh` |
| Shared ring, chunk files, manifest | this document |
| Which code appends which record | the sections below |

All integers are little-endian. A *word* is an unsigned 64-bit integer. A word's
*index* counts from 0 in its stream and never wraps.

## Words

Every word is a branch word, a function entry, a record header, or one of the
words its record names. Only the last sort may be 0.

**Branch word** (bit 63 clear). The highest set bit is a marker. The bits below
it are decisions, the oldest highest. A word holds at most 62, so a full word
has its marker in bit 62. The value 1 holds none. A run of decisions continues
across consecutive branch words, whatever each of them holds.

**JavaScript entry word** (bits 63 and 62 set). One word, because a function
entry is the most frequent record.

| Bits | Field |
| --- | --- |
| 61..60 | route, see [JavaScript](#javascript) |
| 59..32 | function number |
| 31..0 | caller's bytecode offset |

**Record header** (bit 63 set, bit 62 clear).

| Bits | Field |
| --- | --- |
| 61..56 | kind |
| 55..48 | count: how many words of this record follow the header |
| 47..0 | payload |

A reader can step over a kind it does not know, but must then report the stream
as not fully understood. Reserved fields are 0 when written and are refused when
they are not 0. A value that does not fit its field is a writer's bug and stops
the process: nothing is ever cut to fit.

**Order.** Words are in execution order. A decision is appended at the moment it
is taken, after anything the deciding instruction called. Before a record is
written the branch word in progress is finished, so a record always stands
between the decisions before it and those after it.

**Isolates.** With the flag set, V8 starts a stream in every isolate that
reads a startup snapshot, so an isolate with no stream is one that builds a
snapshot or has none to read. Such an isolate cannot make an instance of a Wasm
module: V8 stops the process with a message at the instantiation, before any
code of it can run, because generated code writes to the stream without a test.
The flag does not belong in a process that builds a snapshot. An isolate that
has a stream and no sink still records, in memory up to a bound and then as
counted drops, and loses that when the isolate ends. V8 cannot know that no
sink will come, so the embedder guarantees it: every isolate of a process that
has the flag either gets a sink or is reported as one that has none, and a
stream's coverage bits speak for that stream only.

**Position.** A place in a stream is `(word, bits)`: `bits` decisions into the
branch word at index `word`. Other evidence names a place by stream and word.

## Common records

`t` is `base::TimeTicks` in nanoseconds, the clock of the session's events.

| Kind | Name | Payload | Words |
| --- | --- | --- | --- |
| `0x01` | `stream_begin` | version, 1 | `t`; V8 version (`major<<48 \| minor<<32 \| build<<16 \| patch`); V8 flag hash; coverage |
| `0x02` | `time` | 0 | `t` |
| `0x03` | `event` | 0 | the 40 words of one 320-byte native event record |
| `0x04` | `blob_begin` | blob kind | blob number, byte length |
| `0x05` | `blob_data` | bytes in this record, 1 to 2040 | the bytes, padded with zeros |
| `0x06` | `blob_end` | 0 | none |
| `0x07` | `checkpoint` | 0 | this header's own index, which V8 fills in; `t` |
| `0x08` | `stream_end` | reason: 1 isolate gone, 2 session ended | this header's own index, which V8 fills in |
| `0x09` | `task_begin` | task kind | `t` |
| `0x0a` | `task_end` | task kind | none |

`stream_begin` is the first record of every stream. Its coverage says what
cannot run unrecorded in this process: bit 0 JavaScript, bit 1 Wasm, bit 2
outside inputs. V8 sets a bit from the flags in force, so a browser that lets
JavaScript reach an optimizing compiler, or Wasm leave Liftoff, has no such bit
and no stream of it is complete. An `event` record repeats an
event this thread also sent through the ordinary queue. The copy here survives a
dead browser or broker, and its place orders the event among the decisions.

A blob is one `blob_begin`, its `blob_data` records and one `blob_end`, with
nothing between them. Blob numbers count from 1 in each stream. The reader
computes a blob's SHA-256; the stream carries no digest of its own.

| Blob kind | Content |
| --- | --- |
| 1 | `js_bytecode_table`, see [JavaScript](#javascript) |
| 2 | `js_function_code`, see [JavaScript](#javascript) |
| 3 | `wasm_module_bytes`, the module's wire bytes |
| 4 | `source_text`, UTF-8 with a lone surrogate as its three-byte form: the text of a script, or its name, see `js_script` |
| 5 | `input_value`, reserved for outside inputs |

| Task kind | Started by |
| --- | --- |
| 1 | embedder call: a script, event, timer or any other call from Blink that reaches JavaScript with no JavaScript or builtin frame between. An embedder callback that JavaScript itself called, and a call made inside a task of kind 8, 9 or 10, belong to the task that holds them |
| 2 | microtask: callable |
| 3 | microtask: native callback |
| 4 | microtask: fulfil reaction |
| 5 | microtask: reject reaction |
| 6 | microtask: resolve a thenable |
| 7 | microtask: resume an async function |
| 8 | finalization registry cleanup |
| 9 | console or inspector evaluation |
| 10 | interrupt callback |

## JavaScript

While recording, JavaScript runs in the Ignition interpreter only, and no
bytecode comes from a code cache, so every function that runs was generated with
its `TraceEnter` bytecode at offset 0 and has one `js_function` record before
its first entry, and the script it belongs to has one `js_script` record before
that `js_function`.

| Kind | Name | Payload | Words |
| --- | --- | --- | --- |
| `0x10` | `js_function` | function number | script ID (low 32 bits), function literal ID (high 32); start position (low 32), end position (high 32); blob number of its code; flags |
| `0x11` | `js_entry_wide` | route | function number, caller's bytecode offset. Only for a function number of 2^28 or more |
| `0x12` | `js_switch` | the table index taken, or 2^48 - 1 for none | none |
| `0x13` | `js_unwind` | bytecode offset of the popped frame | function number (low 32 bits), flags (high 32): 1 the frame had entered (its offset is above 0), 2 frame restart, 4 not catchable |
| `0x14` | `js_catch` | handler offset | one word: function number (low 32 bits), the frame's bytecode offset when the exception left it (high 32). Function number 2^32 - 1 names a frame with no `TraceEnter`, which a `js_uncovered` of reason 4 has already said |
| `0x15` | `js_realm` | the realm's name: its debug context ID, or 2^40 plus a number for a realm that has none | none |
| `0x16` | `js_uncovered` | reason | none |
| `0x17` | `js_script` | script ID (32 bits) | blob number of the script's whole source (0 for none); the source's length in UTF-16 units; blob number of its name or URL (0 for none); flags |

Function numbers count from 0 in each stream, in the order functions first ran.
A function's `TraceEnter` operand holds 2^32 - 1 until then, so every
function's bytecode starts with the same six bytes (`ExtraWide`, `TraceEnter`,
a 32-bit operand), and the first entry writes the number over them. A function
that unwinds before its `TraceEnter` ran, such as one whose frame overflowed the
stack in the entry trampoline, or one an interrupt such as a termination reached
in that trampoline's stack check, is numbered by that unwind. Its `js_unwind`
has flag 1 clear and offset 0 (V8 marks a frame there with -1). `js_function`
flags: bits 7..0 V8's `FunctionKind`, bit 8 top-level code, bit 9 class member
or static initializer. Its positions are the `SharedFunctionInfo`'s.

**Scripts.** `js_script` is written once for each script in a stream, before the
first `js_function` that names the script, and a reader must refuse a
`js_function` whose script ID (other than 0, which is no script) has no
`js_script` before it, and a second `js_script` for the same ID. A script ID
names one script for the life of the stream, so a script that runs in several
realms is written once. The record follows its blobs: first the source, then
the name, each a `source_text` blob of its own.

- The source blob holds the whole text with no cap, as UTF-8 in which a lone
  surrogate keeps its three-byte form (`ED A0..BF 80..BF`) and a surrogate pair
  is one four-byte form. Writing a pair as two three-byte forms is wrong and a
  reader refuses it. The length word counts UTF-16 units, which is what the
  source positions of `js_function` and `js_function_code` count, so a reader
  turns the bytes back into units before it uses a position. NUL is a byte like
  any other, and an empty source is a blob of no bytes, not blob 0.
- The name is the name the embedder gave the script, which is the URL for a
  script from a page. Blob 0 means there is none: an eval, a Function
  constructor script, or a script compiled with no name.
- Flags: 1 compiled by eval (direct or indirect), 2 a module, 4 the source has a
  lone surrogate, 8 V8 has no source for the script, 16 compiled by the Function
  constructor. With flag 8 the source blob and the length are 0. The record is
  then written all the same, so a script whose text is gone is told apart from
  one the stream never saw. Flag 4 lets a reader that cannot hold a lone
  surrogate (a UTF-8 string, say) know before it decodes.
- The caller of an eval is not in the record: the first function of the eval
  script has an entry whose caller is the frame that called `eval`.
- The blobs wait for room like every other word, so a source is never cut to fit
  and a stream that is full loses it whole and visibly, in the lost words. V8
  reads the text through a small window, twice (once for the size, once for the
  bytes), and makes no copy of it.

**Uncovered.** `js_uncovered` says that, from this record on, the stream does
not describe all the JavaScript that ran, whatever `stream_begin` claimed. **A
reader clears the JavaScript coverage bit, and only that bit, at the first
one** and treats the stream as incomplete in its JavaScript from there. The
Wasm bit and the outside-inputs bit stay as `stream_begin` set them, because a
frame with no `TraceEnter` says nothing about Wasm or about what the host fed
in: a stream whose coverage word is 3 (JavaScript and Wasm) reads as 2 after
it, and the Wasm in it is still whole whatever happened to the JavaScript around
it. V8 appends it once for each reason, in place of a failed check that
would take the page down:

| Reason | Meaning |
| --- | --- |
| 1 | the function that ran `TraceEnter` has no `TraceEnter` at offset 0, so it cannot be numbered. No entry is recorded for it |
| 2 | `TraceEnter` ran and no interpreted frame stands under it. No entry is recorded |
| 3 | the caller of an entry has no `TraceEnter`: its decisions belong to no function the stream names |
| 4 | an exception removed, or stopped in, a frame with no `TraceEnter` (named by function number 2^32 - 1) |
| 5 | bytecode from a snapshot has no `TraceEnter`, and V8 could not discard it |

Nothing in V8 or in the Brave build makes a frame without `TraceEnter` today:
every script compiles with it, no code cache is read, and no tier but Ignition
runs. The record is for the day one does.

**Snapshots.** A snapshot made without `--reb-recording` holds bytecode that has
no `TraceEnter`, and one made with it holds numbers from another stream. When a
recording isolate finishes deserializing the startup snapshot or a context, it
discards the compiled state of every function whose bytecode has no
`TraceEnter`, and the closures that ran it, so that the next call compiles it
again from source with `TraceEnter`. It sets the operand of every `TraceEnter`
it keeps back to unnumbered. What it cannot discard is named by reason 5.

**Decisions.** One bit, 1 when the jump is taken, for every conditional jump
bytecode, its constant forms included. `JumpLoop` appends 1 each time it runs,
so a loop without a condition still counts. `SwitchOnSmiNoFeedback` and
`SwitchOnGeneratorState` append `js_switch` instead. `Return` and
`SuspendGenerator` append one bit that is always 0, as the last thing before the
frame is left: after everything in the bytecode's handler that can throw, be
interrupted or call out, so that a frame that appended it has returned and one
that threw has not (it has a `js_unwind` instead). Nothing is appended for that
frame after it. A reader must refuse a 1 there.

**Entries.** `TraceEnter` appends an entry with its route:

| Route | Caller |
| --- | --- |
| 0 | a JavaScript frame, directly |
| 1 | a JavaScript frame through a builtin, such as `map`, a getter, a proxy trap or a construct stub |
| 2 | the host. The caller's offset is that of the nearest JavaScript frame below, or 2^32 - 1 when there is none |
| 3 | Wasm. The caller's offset is 2^32 - 1, whether or not a JavaScript frame is below the Wasm frames |

The route and the caller's offset must agree with the bytecode the caller is
parked at, and a reader checks it: a direct entry (0) comes from a call
bytecode (a name that starts with `Call` and is not `CallRuntime`,
`CallJSRuntime` or `CallIntrinsic`). An entry from Wasm (3) names no caller
offset: the stream names where the JavaScript frame below the Wasm frames is
parked in the `wasm_enter` that began them, which a stream that covers Wasm
(coverage bit 1) holds. A reader of JavaScript records alone knows only that the
frame is the one on top of its stack.

**Which frame called.** The caller of an entry is the frame on top of the
reader's stack, always. The reader takes a frame off its stack at the 0 of a
`Return` or `SuspendGenerator`, or when a `js_unwind` removes it, so a frame that
has returned is gone before the next entry arrives. An entry that names a caller
offset *X* is made by the top frame, which must reach the instruction at *X*
from where it stands with no decision to take from the stream, and that
instruction must be able to start JavaScript (it is no jump, switch or return,
and a direct entry needs a call bytecode). A reader never searches for another
frame: if the top frame cannot have made the call, the stream is wrong.

The bit exists because a return that leaves no word lets two executions leave the
same words. Take `main` with `f(); g();` and `f` with `...; builtin(); return`,
where the call of `builtin` in `f` and the call of `g` in `main` stand at the
same bytecode offset *X*. The words `entry f, entry g (caller X)` fit both
"`f` called `g`" and "`f` called the builtin, returned, and `main` called `g`".
The same holds for `function f() { g(); throw 1 }` with no decision between:
`entry g, js_unwind f` is not readable while `g` still stands on the reader's
stack. With the 0 of `g`'s return in between, both are exact. A model of the
old format found more than one execution for the same words in 222 of 999 small
programs, and none with the bit.

An entry from Wasm names no caller offset, so a reader of JavaScript records
alone knows which frame called (the top one) but not at which of its calls; a
stream that covers Wasm names it in the `wasm_enter` that began the Wasm frames.
An entry with offset 2^32 - 1 and route 1 or 2 has no JavaScript frame below it,
and a resumed generator, an `await` and a reaction job are entries like any
other. All of this holds for a whole stream (see Complete): in one that is not,
or after a `js_uncovered`, the reader's stack may lack the frames that
`TraceEnter` never numbered, whose returns still append their 0.

A caller's frame is parked at the bytecode the offset names, before that
bytecode's own decision. Every bytecode offset in the stream is the one an
interpreter frame holds: the offset of the first byte of the instruction, so of
its `Wide` or `ExtraWide` prefix when it has one. V8 takes the prefix into
account when it saves the offset of a frame. Jump distances count from the
bytecode proper, one byte after such a prefix. A frame whose bytecode has no
`TraceEnter` is named by function number 2^32 - 1 in `js_unwind` and
`js_catch`. `js_realm` stands just before the first entry of a stream, and
before every entry whose native context differs from the one the last
`js_realm` named. Returning from another realm records nothing, so the next
entry in the caller's realm names it again. A realm's name is its debug context
ID (a 32-bit integer above 0) when the inspector gave it one. A realm without
one is named 2^40 plus a number that counts from 1 in the stream, in the order
the realms are first named, so two such realms are told apart. A realm that gets
its ID after it ran is named a second time by the ID: the stream cannot tell the
two names are one realm.

**Leaving.** A frame leaves in exactly one of two ways, and each leaves one
word. `Return` and `SuspendGenerator` append the 0 described under Decisions.
An exception appends one `js_unwind` for each JavaScript frame it removes, the
innermost first, then `js_catch` if a JavaScript handler takes it. This covers a
termination, a stack overflow and the restart of a frame by the debugger. A
suspended generator leaves through `SuspendGenerator`, which returns from the
frame itself; its resume is an entry followed by `js_switch` from
`SwitchOnGeneratorState`. An `await` is a `SuspendGenerator`, a derived
constructor leaves through `Return`, and `generator.return()` and
`generator.throw()` resume the frame and then leave by one of the two ways.

**Under a debugger.** A breakpoint replaces a bytecode in a copy of the
function's bytecode with `DebugBreak`, and the interpreter runs the original
bytecode's handler after the pause. The stream does not change: frames hold the
offsets of the original, the code blob describes the bytecode as generated, and
the function's number is in the `TraceEnter` of both arrays. A reader sees no
sign of a breakpoint, and none of the stream's decisions move.

**`js_bytecode_table`** is JSON, once per stream before the first `js_function`:

```json
{"schema": "reb-js-bytecode-table-v1", "v8": "15.7.1.2",
 "bytecodes": [{"id": 0, "name": "Wide", "flags": [], "operands": [],
                "sizes": [[], [], []]}]}
```

`operands` names each operand's type and `sizes` gives its size in bytes at
single, double and quadruple scale, so a reader needs no V8 of its own.
`flags` lists V8's own answers about the bytecode, so that a reader does not
guess them from names: `jump` (including `JumpLoop`), `conditional_jump`,
`constant_jump` (its distance is a constant-pool Smi), `forward_jump`,
`switch`, `returns` (`Return` and `SuspendGenerator`) and `throws`. A reader
that meets a jump or a switch it does not know must stop, not walk past it.

**`js_function_code`** is binary. Every part is padded to 8 bytes.

| Part | Content |
| --- | --- |
| header | eight 32-bit integers: version 1, bytecode bytes, handlers, positions, constants, parameters (V8's count, the receiver included), registers, incoming new.target or generator register (2^32 - 1 for none) |
| bytecode | the bytes, with the `TraceEnter` operand set to 0 |
| handlers | four 32-bit integers each: start, end, handler offset, data |
| positions | three 32-bit integers each: bytecode offset, source position, flags (1 statement, 2 breakable). The function's own entry position has offset 2^32 - 1 |
| constants | a 32-bit type and a 32-bit byte length, then the bytes: 0 other (none), 1 small integer (signed 64-bit), 2 number (64-bit float), 3 string (UTF-8), 4 function literal ID (32-bit). Constants follow each other with no padding between them |

Identical code may be stored once: a later `js_function` names the same blob.

## Wasm

While recording, Wasm runs in Liftoff only, and V8 does not inline Wasm into
JavaScript. A *function reference* is an instance number (bits 47..20) and a
function index (bits 19..0).

| Kind | Name | Payload | Words |
| --- | --- | --- | --- |
| `0x20` | `wasm_module` | module number | the 32 bytes of the module's SHA-256, its byte length, blob number of its bytes |
| `0x21` | `wasm_instance` | instance number | module number, then one word per imported function: bit 63 clear for a host function; set for a Wasm function, with its function reference in bits 47..0. More than 254 imports continue in `wasm_instance` records with the same number, each starting with the module number again |
| `0x22` | `wasm_enter` | function reference | bytecode offset of the nearest JavaScript frame below, whether it called directly, through a builtin or through the host; 2^32 - 1 when a Wasm frame is nearer or there is none. A tail call out of a frame that a host entered appends it again |
| `0x23` | `wasm_callee` | function reference | none |
| `0x24` | `wasm_callee_host` | 0 | none |
| `0x25` | `wasm_trap` | function reference | module offset of the instruction (low 32 bits), trap reason (high 32): the `MessageTemplate` value of the V8 named in `stream_begin`; Wasm frames on the stack |
| `0x26` | `wasm_land` | function reference | module offset of the `try` or `try_table` opcode whose handler the search took: the innermost one whose body holds the throwing call. Wasm frames removed above it. For a legacy `try` that ends in `delegate`, this is the delegating `try`, and the symbol that follows is the target's: see *Legacy `delegate`* under Exceptions |
| `0x27` | `wasm_unwind` | Wasm frames removed | none |
| `0x28` | `wasm_stop` | function reference | module offset (low 32 bits), reason (high 32): 1 termination, 2 stack overflow; Wasm frames on the stack. A stop at a stack check in a function's prologue has offset 2^32 - 1, one at a loop header the offset of the `loop` opcode, one in an atomic wait that termination ends the offset of that instruction. A stack overflow's stop is written before the exception that follows it is created, because creating it can run script. A termination's stop is written when the interrupt handling has ended the execution, which runs no script, and before any frame is removed: another thread can request termination at any moment, so V8 never tests for a request and handles it afterwards, which would end frames with no stop |
| `0x29` | `wasm_grow` | memory index | old pages, new pages or 2^64 - 1 for a refusal. Only the `memory.grow` instruction writes it; `WebAssembly.Memory.grow` from JavaScript does not |
| `0x2a` | `wasm_suspend` | stack number: the suspended stack, numbered from 1 in the order the isolate first used them | one word: the Wasm frames the stack holds when it suspends. It can be 0, after a tail call to the suspending import |
| `0x2b` | `wasm_resume` | stack number | none |

Module and instance numbers count from 1 in each stream. An instance number of
2^28 or more, or a function index of 2^20 or more, stops the process with a failed
check, because a function reference could not hold it. A module offset is a
byte offset in the module's wire bytes; 2^32 - 1 means the function prologue. A
count of Wasm frames covers every frame whose prologue bit was appended, so a
function that overflows the stack in its own prologue counts too.

**Decisions**, in execution order:

| Where | Bits |
| --- | --- |
| function prologue, before the stack check | 1, always 1 |
| `if`, `br_if`, `br_on_null`, `br_on_non_null`, `br_on_cast`, `br_on_cast_fail` | 1; 1 when the block is entered or the branch is taken. A `br_on_*` appends its bit also when Liftoff settles it while compiling, because the operand's type says the answer, so a reader never needs V8's type lattice |
| `br_table` with *n* targets besides the default | the smallest width that holds 0..n, at least 1; the clamped index, so *n* is the default. It is the position in the table, not the depth of the label it selects |
| `br` to a loop | 1, always 1. A `br_if`, `br_table` or `br_on_*` that names a loop appends its own decision and nothing more |
| after any call that is not a tail call returns | 1, always 0 |
| at a landing, for a handler with *n* clauses | the smallest width that holds 0..n; the clause taken, or *n* for none. After a legacy `delegate` the handler is the target's, see Exceptions |

`call_indirect`, `call_ref` and their tail forms append `wasm_callee` or
`wasm_callee_host` after their checks pass. A direct call appends nothing: the
callee's prologue bit stands for it. Tail calls have no return bit.

The return bit follows every call that is not a tail call, whoever entered the
calling frame, and not only calls to imports: a callee that tail-calls a host
function leaves no frame behind, so without the bit a decoder could not tell
where that host returned to.

A tail call removes the caller's frame. When the callee is a host function (the
`wasm_instance` record says so for an import, `wasm_callee_host` for an indirect
call), it stands in the removed frame's place: the return bit that follows when
it returns belongs to the frame below, as if that frame had called the host
itself. When no Wasm frame is below, the host returns to whoever entered the
removed frame, and nothing is appended. No record names the stand-in; a reader
that models host frames needs one. To a Wasm function, from a frame that a host
entered, a tail call appends `wasm_enter` for the callee, because the callee
still returns to that host; from any other frame it appends no `wasm_enter`.

Each of these is needed. Without the prologue bit, the loop bit, the return bit,
the one-bit minimum or the frame counts, two different executions can leave the
same words.

**Suspendable (JSPI) stacks.** A function called through `WebAssembly.promising`
runs on a stack of its own. That stack holds Wasm frames only: JavaScript frames
never stand on it. A reader handles `wasm_suspend` and `wasm_resume` like this:

- `wasm_suspend` carries the count *K* of Wasm frames the stack holds. They are
  the *K* topmost frames the reader has, a run whose first frame a `wasm_enter`
  began and in which no other frame was so begun. The reader sets that run aside
  under the stack number and goes on from the frame below it, as if the host
  that started the stack had returned: in the state *host* when a Wasm frame is
  left, otherwise *idle*. The count is needed, because a tail call to the
  suspending import from the bottom frame leaves *K* = 0, and the nearest
  `wasm_enter` would then belong to another stack.
- `wasm_resume` puts the run set aside under that number back on top of whatever
  stands now, which need not be what stood at the suspension: the resumer can be a
  JavaScript microtask, another Wasm function that a host function called, or a
  frame of another suspended stack. The top frame of the run goes on as a frame
  whose host call returns, or throws when the promise was rejected; the return
  bit that follows belongs to the frame that called the suspending import. When
  the resumer is Wasm, its frames stand below the resumed ones, so a count of
  Wasm frames at a trap or stop covers both. An exception leaves the resumed run
  at the stack boundary, where it rejects the promise of the function that
  started the stack; it does not go on into the resumer.
- Several stacks can be suspended at once and resume in any order. A stack that
  is still suspended when the stream ends is no fault: nothing resumed it.
  JavaScript, and Wasm that it enters, can run between a suspend and the resume;
  those records stand beside the set-aside run and do not touch it.
- A call to a suspending import suspends its stack always, also when the value it
  returns is no promise, so `wasm_suspend` and a `wasm_resume` follow each such
  call that ran. When JavaScript frames stand between the stack and the central
  stack (Wasm re-entered by a host function), the import cannot suspend: it
  throws before the host function runs, and no suspend is recorded. The throw is
  an ordinary exception that unwinds the run.
- Stack numbers count from 1 in the order the isolate first used a physical
  stack. V8 pools its stacks, so a stack that begins after an earlier one ended
  may carry the earlier number. A reader keys a run by its number only from the
  `wasm_suspend` to the `wasm_resume`, so a reused number cannot clash.

A tail call to a host function removes the caller's frame and the host function
stands in its place. The stand-in counts as no Wasm frame. Take `enter F`, where
the embedder entered F; F tail-calls the host function H; H enters K, another
`wasm_enter`; K traps. The trap names one Wasm frame, K, whether H or the
embedder entered K, and with or without a JavaScript frame below F. F's frame is
gone in every case. When K returns, the return bit belongs to the frame below F,
or nothing is appended when no Wasm frame is below.

**Exceptions.** A search for a handler walks the stack from the innermost frame.
Each unbroken run of Wasm frames it removes appends one `wasm_unwind`; each
JavaScript frame appends one `js_unwind`. The boundary of a suspendable (JSPI)
stack also ends a run, whether the exception is a trap, a throw or a rejection
resumed into the suspended frame. The search ends in `wasm_land` (its
count is the run directly above the handler, which then has no `wasm_unwind`),
in `js_catch`, or at a host frame with neither.

**JavaScript and Wasm together.** A stream that covers both holds the records of
both in one order, and a reader keeps one stack of frames of both kinds. A
`wasm_enter` names the JavaScript frame that called Wasm by the offset it is
parked at, as a `js_entry` names its caller; the Wasm frame's prologue bit
follows it. JavaScript that a Wasm frame calls is the next `js_entry`, of route
3, and one that a host function called from Wasm is of route 2; both are made by
the Wasm frame on top. The `0` that a JavaScript frame appends as it returns
comes before the return bit of the Wasm frame that called it, and a Wasm frame
that JavaScript entered leaves with no bit: the JavaScript frame goes on from
the call it was parked at. Reading Wasm and JavaScript decisions apart needs both
bytecodes, and a reader without Wasm support must stop at the first Wasm entry
instead of guessing. An exception walks the frames from the innermost, so
what it removes is told in stack order, callee first: each JavaScript frame
appends its own `js_unwind` (or `js_catch`), and each unbroken run of Wasm
frames between them one `wasm_unwind`, before the record of the frame that ends
the run.

**Legacy `delegate`.** A `try ... delegate N` has no clause. It forwards the
exception to the block that `N` names, counted outward from the block that
encloses the `try` (0 is that block). A target that is itself ended by
`delegate` hands the exception on the same way, so the exception reaches the
first target that no `delegate` ends. V8 takes the handler of the delegating
`try`, so the landing names that `try`, the innermost one whose body holds the
throwing call, and never the target. What follows depends on the target:

- A `try` of the same function: one decision symbol follows the landing and
  belongs to the *target*. Its width comes from the target's clause count *n*
  and its value is the clause taken, or *n* for none (every `catch` of the
  target names another tag). For none, the exception goes on from the target,
  and a further `wasm_land` follows when an enclosing handler takes it, as after
  a rethrow.
- The caller, when `N` names the function's own label: no symbol follows,
  because no clause is tested. The frame is not landed in. It counts among the
  frames of the next `wasm_unwind`, or of the `wasm_land` that a handler in a
  caller takes.

The `try_table` instruction has no `delegate`; its landing names the
`try_table` and is followed by its own symbol as the Decisions table says.

## What the Wasm records do not carry

Two outcomes have no Wasm record. A reader that needs them takes them from the
record that does carry them, and a reader that has only the Wasm records must
not guess.

- **A host function that a tail call reached with no Wasm frame below.** The
  frame that tail-called it is gone, so when the host function returns or throws
  there is no frame to give a return bit or a `wasm_unwind`, and nothing is
  appended. A JavaScript host function leaves its own records: the `Return` it
  executes in its decision path, and for an exception `js_unwind` for each of its
  frames, then `js_catch` where one takes it. A native host function leaves none
  in this stream, except for the outside inputs it reads.
- **Whether a promise a stack waited on was fulfilled or rejected, when the stack
  holds no Wasm frame (*K* = 0).** `wasm_resume` carries no mode. With *K* of
  1 or more, a rejection shows in the resumed frame as `wasm_land` or
  `wasm_unwind`, and a fulfilment as neither. With *K* = 0 nothing in the Wasm
  records tells them apart. The microtask that resumes the stack is a promise
  reaction, so the `task_begin` that starts it says how the promise settled:
  task kind 4 for a fulfil reaction, 5 for a reject reaction.

## Outside inputs

Kinds `0x30` to `0x3d` carry what crosses between the page and the host: calls,
results, and values from clocks, random numbers and the network. They are
defined in the change that records them.

## Shared ring

Each stream is written to one ring file that the producer and the recorder
service both map. The file is a 4096-byte header and then `capacity` words.
Word `i` lives at `4096 + 8 * (i mod capacity)`. `capacity` is a power of two, at
least 512. One word would never do: the word in progress keeps its place until
the next one exists.

| Offset | Size | Field | Written by |
| --- | --- | --- | --- |
| 0 | 8 | magic, `REBRING1` | recorder |
| 8 | 4 | version, 1 | recorder |
| 12 | 4 | header bytes, 4096 | recorder |
| 16 | 8 | capacity in words | recorder |
| 24 | 8 | stream number, from 1 in the session | recorder |
| 32 | 8 | session ID | recorder |
| 40 | 4 | process ID | producer |
| 44 | 4 | thread ID | producer |
| 48 | 4 | thread kind: 1 main, 2 dedicated worker, 3 shared worker, 4 service worker, 5 worklet, 6 audio worklet | producer |
| 64 | 8 | `finished`: how many words will not change again | producer |
| 72 | 4 | producer state: 0 free, 1 writing, 2 ended, 3 gave up waiting | producer |
| 76 | 4 | producer is waiting | producer |
| 128 | 8 | `drained`: how many words the recorder has stored | recorder |
| 136 | 4 | wake word, changed with every `drained` | recorder |
| 144 | 8 | recorder heartbeat, `t` | recorder |
| 152 | 4 | recorder state: 0 storing, 1 stopped for good (session ended, disk full) | recorder |
| 192 | 8 | words the producer discarded after it gave up | producer |

Everything else in the header is reserved. `finished` and `drained` are stored
with release order and read with acquire order. The producer may write word `i`
only while `i < drained + capacity`.

The word at index `finished` is always readable and holds the decisions taken
since. So a killed producer loses no finished word and no decision. The recorder
stores every finished word and then, unless the producer ended or gave up, the
word in progress as the last word of a `producer_gone` stream.

Only a reader can judge that last word, because the recorder does not read
records:

- As a branch word, an entry or a header that names no words, it counts.
- As a header that names words, it starts a record that was cut.
- Among the words of a record it is **not** evidence, whatever its value: V8
  prepares each word as an empty branch word, 1, before it stores the real one.
  The record was cut.
- 0 holds nothing. It is the only word of a producer that was killed before its
  first.

A producer without room waits on the wake word in shared memory. It never waits
for a message. Nothing that frees room may need the thread that waits: the
thread is an isolate's thread, V8 does not park it while it waits (a garbage
collection that needs its safepoint, a task posted to it and a message it would
answer all stay blocked), and V8 can wait inside work that holds raw object
pointers with allocation disallowed, such as naming a JavaScript function. Each wait is timed, and the producer gives up when the recorder
says it stopped, when its heartbeat is older than 10 seconds, or when 30 seconds
pass without progress. It then stores state 3 and keeps running without
recording. Ten seconds let a crashed recorder be started again, map the same
rings and go on without a loss. Every thread that runs scripts waits by the same
rule, an audio worklet too: its sound breaks up instead of its stream. The
browser's IO thread never waits.

## Stored files

The recorder writes `recording/` in the session folder:

| File | Content |
| --- | --- |
| `streams/<stream>/<n>.rebr` | chunk `n` of a stream, from 0 |
| `manifest.json` | `reb-recording-manifest-v1`, replaced whole |

The folder and its files, the ring files included, are readable by the user only
(0700 and 0600). They hold page source, module bytes, event copies and, later,
values from the network, so they are sensitive capture like retained request
content: `capture clear` removes them, evidence packages never contain them, and
the recorder stops with `disk_full` before it would leave less free disk than
the artifact receiver's reserve. Over MCP, blobs and input values follow the
content permission; counts, offsets and function numbers do not need it.

A chunk is a 64-byte header and then words without gaps. All of a stream's
chunks but the last hold 2,097,152 words (16 MiB).

| Offset | Size | Chunk header field |
| --- | --- | --- |
| 0 | 8 | magic, `REBCHNK1` |
| 8 | 4 | version, 1 |
| 12 | 4 | codec, 0: plain words |
| 16 | 8 | stream number |
| 24 | 8 | chunk number |
| 32 | 8 | index of its first word |
| 40 | 8 | words; 0 while the chunk is still written, when the file size says |

```json
{"schema": "reb-recording-manifest-v1", "session_id": "42", "closed": true,
 "incomplete": [],
 "streams": [{"stream": 1, "process_id": 501, "thread_id": 7, "thread_kind": 1,
   "state": "ended", "words": 2100000, "discarded_words": 0,
   "chunks": [{"words": 2097152, "sha256": "..."},
              {"words": 2848, "sha256": "..."}]}]}
```

`state` is `writing`, `ended` (the producer finished the stream),
`producer_gone` (the process died and every word it stored was kept), `gave_up`
(the producer stopped waiting; the stream is whole up to `words`) or
`disk_full`. `sha256` covers a chunk's words. `closed` becomes true when the
recorder has stored every stream of the session and synced the files to the
drive. `incomplete` lists reasons that concern the whole session.

## Complete

A stream is whole when all of this holds, and a reader checks it from the files
alone:

1. The manifest is closed and lists the stream as `ended` or `producer_gone`.
2. The chunks are contiguous from word 0, their digests match, and they hold
   exactly `words` words.
3. The first record is `stream_begin`, its coverage has bits 0 and 1 and no
   `js_uncovered` follows it, and every `checkpoint` and `stream_end` names its
   own index.
4. Every record is whole. In a `producer_gone` stream the last may be cut short,
   by the rule for its last word.
5. The decoder consumes every word and every decision, and finds every function,
   module and blob it needs.

Conditions 1 to 4 say the recording kept everything it was given. Condition 5
says it was given everything.

A whole stream still does not tell: the order of racing accesses to shared
memory, how long the page would have taken unrecorded, and what ran between the
last stored word and a kill. Between two decisions that last stretch is at most
one straight piece of code.
