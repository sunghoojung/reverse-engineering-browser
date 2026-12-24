# Native recording stream, versions 1 to 3

A recording stream says what one V8 isolate's thread executed, in order, with
nothing dropped. A reader that has the stream can rebuild the exact sequence of
JavaScript bytecodes and Wasm instructions, and knows which scripts, modules,
events and outside inputs belong to each point of it.

Streams exist only in a session started with `complete_recording`
(`--reb-complete-recording`, off by default), in a browser whose V8 runs with
`--js-flags=--reb-recording`. Every other session has none and pays nothing,
except one started with `light_recording`: its stream, version 3 (version 2 from
v0.6.1), holds what entered the page's code and none of its steps
([The light stream](#the-light-stream)). Everything below is about version 1
unless it says otherwise.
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
| `0x01` | `stream_begin` | version: 1, or 2 or 3 for a [light stream](#the-light-stream) | `t`; V8 version (`major<<48 \| minor<<32 \| build<<16 \| patch`); V8 flag hash in bits 31 to 0 and the [digest of the recorder's sources](#the-digest-of-the-sources) in bits 63 to 32; coverage |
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
cannot run unrecorded in this process: bit 0 (the value 1) JavaScript, bit 1
(the value 2) Wasm, bit 2 (the value 4) outside inputs. V8 sets a bit from the
flags in force, so a browser that lets JavaScript reach an optimizing compiler,
or Wasm leave Liftoff, has no such bit and no stream of it is complete. An `event` record repeats an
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
| 5 | `input_value`: the bytes of a string, a big integer or a buffer, as the cell or record that names the blob says, see [Outside inputs](#outside-inputs) |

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

### The digest of the sources

What a recorder writes and what a replay does change together, without a new version
of this format. A program that replays recordings is built from the sources of the
browser that made them, and one that was left from an earlier build takes what is new
in a recording for an error of the page. So both carry a digest of those sources, and
the program compares the two. It is the first 32 bits of a SHA-256 over every file of
V8's `src/` and `include/` that names the recorder
(`tools/reb-sources-digest.py` of V8 patch `0056`, which the build runs), and never 0.
A reader compares it with another one and reads nothing else in it. It is 0 in
recordings of a browser without that patch.

## JavaScript

While recording, JavaScript runs in the Ignition interpreter only, and no
bytecode comes from a code cache: the launcher starts the browser with
`--v8-cache-options=none`, and V8 itself writes no cache while it records and
refuses one written without recording, whose flags differ. So every function
that runs was generated with its `TraceEnter` bytecode at offset 0 and has one
`js_function` record before its first entry, and the script it belongs to has
one `js_script` record before that `js_function`.

| Kind | Name | Payload | Words |
| --- | --- | --- | --- |
| `0x10` | `js_function` | function number | script ID (low 32 bits), function literal ID (high 32); start position (low 32), end position (high 32); blob number of its code; flags |
| `0x11` | `js_entry_wide` | route | function number, caller's bytecode offset. Only for a function number of 2^28 or more |
| `0x12` | `js_switch` | the table index taken, or 2^48 - 1 for none | none |
| `0x13` | `js_unwind` | bytecode offset of the popped frame | function number (low 32 bits), flags (high 32): 1 the frame had entered (its offset is above 0), 2 frame restart, 4 not catchable |
| `0x14` | `js_catch` | handler offset | one word: function number (low 32 bits), the frame's bytecode offset when the exception left it (high 32). Function number 2^32 - 1 names a frame with no `TraceEnter`, which a `js_uncovered` of reason 4 has already said |
| `0x15` | `js_realm` | the realm's name: its debug context ID, or 2^40 plus a number for a realm that has none | none |
| `0x16` | `js_uncovered` | reason | none |
| `0x17` | `js_script` | script ID (32 bits) | blob number of the script's whole source (0 for none); the source's length in UTF-16 units; blob number of its name or URL (0 for none); flags; origin: the line offset (bits 31..0) and the column offset (bits 63..32) |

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
the name, each a `source_text` blob of its own. Its body is five words, and a
reader refuses any other count.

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
- Origin: the line offset in bits 31..0 and the column offset in bits 63..32 of
  the origin the embedder gave the script (the resource line and column offset
  of V8's `ScriptOrigin`), each the 32-bit `int` V8 holds, so a negative offset
  is its two's complement. Both are 0 for an eval, a Function constructor script
  and a script compiled with no name (V8 keeps the offsets only with a name).
  They are part of the line and column V8 shows, in `Error.stack` and in
  `StackFrame`, and a page can branch on that text, so the record holds them.
  A reader makes the place V8 shows from a source position like this. The line
  is the number of line terminators that end before the position in the source
  units (`\n`, `\r`, `\r\n` as one, U+2028 and U+2029), and the column is the
  number of units since the last one, both counting from 0. Unless the script has a
  sourceURL (next bullet), it adds the line offset to the line, and the column
  offset to the column of a position on line 0 only. It adds 1 to both to show
  them. V8 prints no location for a shown line or column of 0, which only a
  negative offset can give.
- The name V8 shows is not always the name word. A `//# sourceURL=` or
  `//@ sourceURL=` comment in the source takes its place, in `Error.stack` and in
  `StackFrame::GetScriptNameOrSourceURL`, and V8 then takes the origin offsets
  off again, so a script with a sourceURL is shown at the line and column of its
  own source. The comment is part of the source blob, so the record has no word
  for it and a reader reads it there. V8's scanner reads it as a `//` comment
  that starts with `#` or `@`, exactly one white space character, `sourceURL`,
  `=`, optional white space, the URL (up to white space) and nothing but white
  space to the end of the line. The last such comment in the source decides, and
  one that is malformed or empty leaves the script with no sourceURL, so the
  name word is shown. A script that has neither is shown as `<anonymous>`. It is
  a comment only where JavaScript reads a comment: the same text in a string, a
  template literal, a regular expression or after another `//` on its line is
  not one, so a reader that must be exact in those cases scans the source as
  JavaScript, not as text. The comment also applies to an eval and a Function
  constructor script, whose name word is 0.
- The caller of an eval is not in the record: the first function of the eval
  script has an entry whose caller is the frame that called `eval`.
- The script ID is the one V8 gave the script in the isolate the stream
  belongs to, which is the script ID that the `script_compiled` record of
  [native compiled scripts](native-compiled-scripts-v3.md) carries, so a script
  that compiled and ran is told once by each: one `script_compiled` record (an
  event of the store) and one `js_script` (the stream). A script that compiled
  and never ran has the first only. A compile that failed or that the embedder
  refused (a `SyntaxError`, code generation from strings refused) made no code
  that could run, so it has no `js_script`: its one record is the `script_compiled`
  record of the failed or blocked outcome, which has no script ID and is joined
  by its text. A refused `Function` argument that is an object is both a
  `host_callback` of kind 1 (the question V8 asked and the answer) and that
  `script_compiled` record, and they are two records of two different things.
  The embedder's report of the failure is made after the `host_callback` record
  is complete, so nothing the report causes stands inside the record of the
  question.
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
bytecode (a name that starts with `Call` and is not `CallRuntime` or
`CallRuntimeForPair`). `CallJSRuntime` is one: V8 calls `Reflect.apply` with it
for a call with more than one spread, `f(...a, ...b)`, and `Reflect.apply` hands
its frame to the function. An entry from Wasm (3) names no caller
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

The handlers are V8's own table, in V8's order: a range that encloses others
stands before the ranges nested in it, and V8 takes, for the offset an exception
left a frame at, the last range that covers it (`start <= offset < end`), the
innermost. A reader does the same: the handler a `js_catch` names is the one of
that range, and the first covering range would be the outermost.

Identical code may be stored once: a later `js_function` names the same blob.

## Wasm

While recording, Wasm runs in Liftoff only, and V8 does not inline Wasm into
JavaScript. A *function reference* is an instance number (bits 47..20) and a
function index (bits 19..0).

| Kind | Name | Payload | Words |
| --- | --- | --- | --- |
| `0x20` | `wasm_module` | module number | the 32 bytes of the module's SHA-256, its byte length, blob number of its bytes (0 for none, in a [light stream](#the-light-stream) of version 3 alone) |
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

**Relation to the module records.** The compiled-script records of
[native compiled scripts](native-compiled-scripts-v3.md) (V8 patch `0027`) report
each module object when V8 makes it, with the module's script ID, and the same
bytes again for every module object made from them. `wasm_module` is written
once for each native module of V8 in a stream, at the first instance made from
it or the first entity that names it, and holds the SHA-256 and length of the
same wire bytes. Several module
objects (each with its own script ID and report) can share one native module,
and two native modules of the same bytes have the same digest, so the stream
and the store are joined by digest and length, not by script ID, which the
stream does not carry. A module that was compiled and never instantiated has
the store's record and no `wasm_module`, unless an entity names it: no code of
it ran. A module that failed
to compile or was refused has only the store's record.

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

Kinds `0x30` to `0x3d` carry everything that crosses between the page's code
and what is not the page's code: the browser (the *embedder*) and the machine.
Page code can only be told something by a *crossing*, and each crossing is a
record:

| Crossing | Records |
| --- | --- |
| page code calls the embedder: a function, a constructor, an accessor, an interceptor | `host_call`, `host_return` |
| the embedder runs page code: a callback, an event, a script, a microtask checkpoint | `host_enter`, `host_exit` |
| the embedder settles a promise | `host_settle` |
| V8 asks the embedder (code generation from strings, dynamic import, `import.meta`, stack trace formatting, feature switches) | `host_callback` |
| V8 asks the machine (clock, random seed, `Atomics.wait`, stack and memory limits, locale, time zone) | `host_read` |
| the embedder changes a buffer page code can read | `host_buffer` |
| the embedder changes an object that crossed before, puts work in the queue of microtasks or feeds a streaming compilation, or reads an object that did not cross | `host_write`, `host_get` |

A crossing is written by the thread that crosses, at the place it happens. A
nested crossing stands between the records of the one that holds it, so the
order of the stream is the call tree and no record carries a sequence or parent
number. These records are written only in a session with content capture: a
stream is sensitive capture, and the values in it appear nowhere else. Over MCP
they follow the content permission.

### Values

A *cell* is one word, or two for a `double`. Bits 63..56 are its tag and bits
55..0 its data. Every number, string and object that crosses is one cell.

| Tag | Name | Data |
| --- | --- | --- |
| `0x00` to `0x03` | `undefined`, `null`, `false`, `true` | 0 |
| `0x04` | `int` | signed 56-bit integer. Every number that is an integer in that range is an `int`, except -0 |
| `0x05` | `double` | 0. The next word holds the IEEE 754 bits, NaN payload and sign included |
| `0x06` | `hole` | how many array elements in a row are not there, 1 to 2^32 - 1; 0 is read as 1. Only inside an array. A run is one cell, so an array of length 2^32 - 1 costs what it holds |
| `0x07` | `attributes` | bit 0 not writable, bit 1 not enumerable, bit 2 not configurable. Stands before the key cell of a property whose attributes are not all clear; nowhere else |
| `0x08` | `string1` | blob number. Every code unit is below 256 and the blob holds one byte for each |
| `0x09` | `string2` | blob number. The blob holds UTF-16 little-endian code units, lone surrogates as they are |
| `0x0a` | `bigint` | blob number. Byte 0 is 1 for a negative value, then the magnitude, little-endian |
| `0x0c` | `object` | bits 55..48 entity kind, bits 47..0 entity number |
| `0x0d` | `not kept` | bits 55..48 reason, bits 47..0 a measure |
| `0x10` to `0x17` | short string | the tag minus `0x10` is the length, 0 to 7, of a string whose code units are all below 256; the first is bits 7..0 |

A string is written as a short string if it can be, else as `string1` if every
code unit is below 256, else as `string2`. The encoding depends on the content
alone, never on how V8 stores the string. A writer may point two cells at the
same blob when their content is equal; a reader does not rely on either.
Other tags are reserved and refused.

A value that is not kept is a `not kept` cell. It names the reason and never
stands in for a value that was kept:

| Reason | Measure |
| --- | --- |
| 1 too large | its size in bytes, or its items for an array |
| 2 too deep | the depth; never written, kept for a reader that meets an older stream |
| 3 too many | never written: a record that does not fit is continued (`host_more`). Kept for a reader that meets an older stream, where it stood as the last word of a cut record and measured the words left out |
| 4 accessor: reading it would run page code | 0 |
| 5 proxy: reading it would run page code | 0 |
| 6 unsupported: a kind of object this contract does not describe | V8's instance type |
| 7 internal: a value no page code can hold | 0 |
| 8 budget: the crossing used up its budget of items | items left |
| 9 unreadable: an inaccessible buffer, or one whose memory went without a `host_write` of kind 18 saying so | 0 |
| 10 not watched: only in a `host_buffer` record, see [Entities](#entities) | 0 |

There is no limit in the design: values are walked with a worklist and written
in pieces, so depth and size cost time and disk, not a cut. Two V8 flags are
safety valves for a value no machine could hold, `--reb-recording-max-value-bytes`
(default 2 GiB) and `--reb-recording-max-items` (default 2^32 per crossing).
Reasons 1, 2 and 8 are reachable only through them or a failed allocation, and
reason 3 never; a site that shows one of them is a defect of the recording and
the reader reports the stream as incomplete.

### Entities

An *entity* is an object, function, symbol or callback that crosses. Entity
numbers count from 1 in each stream, in the order of the first crossing, and
are never reused. The first time an entity crosses, its `host_entity` record
comes first, with its `host_slots` and `host_buffer` records; the group ends at
a record of any other kind. Inside a group a cell may name an entity defined
later in the group, for a cycle.

| Kind | Entity |
| --- | --- |
| 1 | host object: made from an embedder template with or without embedder fields (V8's instance type says which; a DOM wrapper has none), a realm's global object, a `v8::External` (a pointer of the embedder's, of which the page can read nothing), an object with embedder fields, or one with an access check (reading it would run the embedder's check, so the recording does not read it) |
| 2 | function: any callable, including functions made by the embedder |
| 3 | ordinary object. One that crosses first from the page is of this kind only when its prototype is `Object.prototype` or null, else of kind 10; before V8 patch `0051` that held for both ways |
| 4 | array with the realm's `Array.prototype` |
| 5 | error whose prototype is that of `Error` or one of its seven native subclasses |
| 6 | `ArrayBuffer` or `SharedArrayBuffer` |
| 7 | typed array or `DataView` |
| 8 | promise |
| 9 | proxy |
| 10 | any other JavaScript object: a date (whose time value is kept), a `WebAssembly.Module` or `Instance` (named by the record the stream holds for it), a weak collection, a module namespace, a generator, another Wasm object and the like |
| 11 | symbol |
| 12 | callback: an embedder function that page code can call, which has no JavaScript form |
| 13 | `Map` |
| 14 | `Set` |
| 15 | regular expression |
| 16 | boxed primitive: the object a `Number`, `String`, `Boolean`, `BigInt` or `Symbol` wrapper makes |

Two objects need no content although the stream holds none of them:

- A `v8::External` holds a native pointer, which no stream can carry and the
  page cannot read: its map has a null prototype and no property and takes none.
  All the page can tell of it is that it is an object, and which one, and the
  entity number says that.
- A `WebAssembly.Module` or `Instance` is named by a record of this stream.
  Where the page made it, a replay makes it again by running the page. Where the
  embedder handed it in (a module posted to a worker, say), the replay has only
  the stream: a module's bytes are in its `wasm_module` record, which the
  recorder writes for that entity if none stood. A light stream of version 3
  names it [in its own way](#webassembly-in-a-light-stream). Where the stream
  cannot name it, as in every light stream of version 2, the entity has flag bit
  6 and the inputs are not held.

| Kind | Code | Words |
| --- | --- | --- |
| `0x30` | `host_entity` | payload: the entity number. descriptor; name cell; extra |
| `0x31` | `host_slots` | payload: the entity number. index of its first item; the items |

The descriptor is bits 63..56 kind, 55..48 flags, 47..0 size. It is a raw word,
not a cell: the kind of a `Map` is 13, which is also the tag of a `not kept`
cell, so a reader finds `not kept` cells only in the positions of cells and
never scans the words of a record for a tag. Flags: bit 0
shared, bit 1 the object has embedder fields, bit 2 detached, bit 3 content not
recorded, bit 4 resizable, bit 5 the object has own properties besides what the
entity records of it (an array's elements, a `Map`'s entries, a `Set`'s items,
a regular expression's `lastIndex`, a boxed primitive's value and a `String`
object's characters and `length`), and they are not recorded (from V8 patch
`0051` on they are, as [`host_write`](#crossings) records after the group, and the
bit says that V8 could not list them), bit 6 the content
is of a kind this contract does not describe (a weak collection, a generator, a
Wasm object and the like; the size is then V8's instance type, and the entries
the embedder reads or changes later are reached through `host_write` kinds 8 to
13 and `host_get` kind 5). The name cell is a string cell: the constructor name
of kinds 1, 3, 10 and 13 to 16, the name of an error's class, the name of a
function, the description of a symbol (`undefined` for none), the name of a
callback; `undefined` otherwise. The extra words are, for a function, one word,
script ID in the low 32 bits and start position in the high 32, both 0 for a
function the embedder made; for a view, three cells: its buffer as an `object`
cell, its byte offset and its type as `int` cells (1 `Int8Array`, 2
`Uint8Array`, 3 `Uint8ClampedArray`, 4 `Int16Array`, 5 `Uint16Array`, 6
`Int32Array`, 7 `Uint32Array`, 8 `Float32Array`, 9 `Float64Array`, 10
`BigInt64Array`, 11 `BigUint64Array`, 12 `DataView`, 13 `Float16Array`); for a
callback, one `int` cell, the kind of call it serves (the table of `host_call`);
for a `Date` (kind 10, flag bit 6 clear), the time value, which like every number
is an `int` cell or, where it is no integer, a `double` cell; for
a Wasm module or instance (kind 10, flag bit 3), two `int` cells, 1 and the
module number of its `wasm_module` record or 2 and the instance number of its
`wasm_instance` record, which stands before the entity (a reader refuses a
number the stream has no record for), and other cells in a
[light stream](#webassembly-in-a-light-stream); for
a regular expression (kind 15), three cells: its source as `source` gives it,
its flags as `flags` gives them (a string cell) and `lastIndex`; for a boxed
primitive (kind 16), one cell, the primitive it holds; for an error (kind 5), from V8
patch `0053` on, one cell, the message it was made with where that is another one than
`message` now is, and else `undefined`; none for anything else.
**Which extra words stand depends on flag bit 3, content not recorded.** The
extra words of a function, a view and a callback are not content, they say what
the entity is, and stand whatever the flags are (bit 3 is always set for them).
The time value of a `Date`, the three cells of a regular expression, the cell
of a boxed primitive and the cell of an error are content: they stand when bit 3 is
clear, and when bit 3
is set (the entity first crossed from the page, which made it and replays it)
the record ends after the name cell and has none of them. A reader demands the
cells when bit 3 is clear and refuses a record that has them when it is set. Only the
cell of an error can be missing: a stream of before `0053` does not say which message
the error was made with. An
object of kind 10 that is neither a `Date` nor a Wasm module or instance carries
nothing after the name, and has
bit 6 set when its content would have been recorded: a reader reads a time value
for a kind 10 entity only when bits 3 and 6 are both clear.

The size is the array's length (not the number of its items: a run of holes is
one item), the buffer's or view's byte length, the number of properties of kind
3 and 5 that `host_slots` carries, the number of entries of a `Map` and of a
`Set`, and for a callback the same call kind. `host_slots` carries items in
order, each record saying the index of its first one. The items are: the
elements of an array, one cell each, where a run of holes is one `hole` cell and
moves the index on by the length of the run, so the index of an item is its
index in the array; the entries of a `Map` as a key cell and a value cell, in
the order they were added, a deleted entry not there; the items of a `Set`, one
cell each, in the order they were added; for any other object the properties
as pairs of a key cell and a value cell, with an `attributes` cell before the
key when any attribute is set, the index counting the pairs. A key is a string,
an `int` for an index, or a symbol as an `object` cell. Only own data
properties are read. From V8 patch `0053` on, the slots of an object end before its
first property with a getter or a setter function, and the size counts only those in
the slots. That property and every one behind it are
[`host_write`](#crossings) records after the group, kind 15 for one with such a
function and kind 3 for a value, so the order of all stays. `window.CSS`, a plain
object with the getter `highlights` among its functions, is written this way. Before
that patch, and for a property that V8 or the embedder answers itself as it is read, an
accessor is a pair whose value is `not kept` for reason 4. The one V8 itself gives every
error is always read: `stack`. Reading that one
can run the page's `Error.prepareStackTrace`, so its value is a string cell with
what V8 captured, and no code runs:

- the lines of the stack frames as V8 writes them, each starting with a newline
  and `    at `, and none for an error made outside every function. The first line
  is left out, because V8 makes it when the page asks, from the error's name and the
  message it was made with. That is not always the `message` the page sees: Blink makes
  the error of `new URL('::')` with `Invalid URL` and then puts
  `Failed to construct 'URL': ` before it. The cell behind the name of the error says
  the first one. A stream without that cell does not say what the page read;
- or the whole text where the error came with one, as an error another agent
  posted does. A whole text that is empty or starts like the lines of frames
  would read as those, so it stays `not kept`.

A stream of v0.6.1 has reason 4 there for every error the embedder made. The content of a `Map`, a `Set`, a regular expression and a boxed
primitive is read from the object's own tables and fields, never through the
page's code, whatever the page did to their prototypes. **Content is recorded
the first time an entity crosses towards the page** (a result, a settled value,
an argument of an entry). An entity that crosses first from the page (an
argument of a call) has flag bit 3 and no content: the page made it and the page
replays it. An object of the page can also cross towards it first: the embedder found it
inside a value it was given and asks a getter of it, as `structuredClone()` and
`postMessage()` do. It is the receiver of that entry and has its content like any other,
and nothing in the stream says whose it is. Flag bit 3 is also set whatever way they cross for a host object
(the embedder made it and replays it), a function (it is its script or its
callback), a view (it is its buffer and a range), a symbol (it is its
description), a promise and a proxy (the page made them).

A buffer's bytes are `host_buffer` records. A buffer is an `ArrayBuffer`, a
`SharedArrayBuffer` or the memory of a Wasm instance; a view stands for its
buffer. A buffer that first crosses towards the page is written whole. For a
buffer that first crosses from the page nothing is written at the start,
because the page made its content. A buffer that gets a detach key before it crossed
crosses towards the page there: the embedder made it, as WebGPU does for
`GPUBuffer.getMappedRange()`. Before V8 patch `0053` such a buffer has flag bit 3 and
no bytes, as if the page had made it, and nothing says that the page read other ones.

*The stream compares what the embedder was given, and nothing else.* A call
gives the embedder the buffer or the memory it names as its receiver, as an
argument or as the value of a setter, and a range of it: the whole buffer for a
buffer or a Wasm memory, the bytes of the view (its offset and its length, as
they are when the call begins) for a view. When the call begins the stream
copies those ranges. When it ends the stream compares each with its copy, in
blocks of 64 KiB counted from the start of the range, and writes each block that
changed, whole and clipped to the range; the `host_return` says so (flag bit 3).
The cost of a call is therefore the bytes it was given, however large the
memory behind a view is. A range larger than `--reb-recording-max-value-bytes`
is not copied: a `host_buffer` record of flag 2, reason 1, with the offset and
the length of the range stands before the call's own record, and what the call
wrote to that range is not in the stream.

A buffer *another holder owns* is one whose backing store has another reference
than the buffer's own, or that is shared: the embedder kept the memory past the
call, or another agent can reach it. The stream looks when a call that was given
the buffer ends, so a buffer that became held during the call is held from the
end of that call. From then on it compares the ranges the embedder was given
where the page gets control: when a call of the page's ends, before its
`host_return`, and when the embedder enters page code, before the `host_enter`.
It compares those of shared memory, which another agent can write as the page
runs, when a call begins as well. It writes each block that changed since the
last look, so the record stands where the stream saw the change, not where it was
made. The block holds what the embedder wrote and also what the page wrote itself,
which the page's code writes again in a replay. A
range given later is added to the ones watched, and joins them when they touch.

Whoever has such a reference can write the rest of that memory with no call that was
given it, and no crossing says when. So the first time the stream finds one and does
not watch the whole buffer, it writes one `host_buffer` record of flag 2, reason 10,
offset 0 and the length of the buffer: with the end of a call that was given the
buffer, or where it compares when the reference came about elsewhere. The object the
embedder keeps for the buffer itself (`v8::Object::Wrap`; Blink makes a
`DOMArrayBuffer` when a page hands over a buffer or a view) is no such holder. It has
a reference for as long as the buffer lives, but the embedder reaches the memory
through it by the views the page gives, and their ranges are watched. A page that
sends `buffer.subarray(0, n)` therefore has no such record. Before V8 patch `0053` it
stood for every buffer of which a part was given first, also when only that object had
the memory, and for no reference that came about later.

Before V8 patch `0050` the stream looked where a call begins and where the embedder
enters, and not where a call ends. In such a stream a `host_buffer` record with no
flag 2, of memory that is not shared, can stand between a `host_return` or
`host_enter` and the next `host_call`. It holds what the page wrote before that
call, so a replay makes the change where the call begins and not sooner. It also
holds what the embedder wrote in the call before, which the page may have read by
then. The stream does not say which of the two it was.

A buffer detached through the API is a
`host_write` of kind 18 and needs nothing more. A buffer can also lose its memory by
what the page does: a transfer, or a Wasm memory that grows. A replay does that again.
When the embedder still holds that memory it can go on writing to it, and nothing
compares it any more: there is one `host_buffer` record of flag 2 and reason 9 for each
range that was watched, with the offset of the range and length 0. Before V8 patch
`0053` that record stands whenever the page let go of memory with a watched range,
also when nobody else had it.

### Crossings

| Kind | Code | Payload | Words |
| --- | --- | --- | --- |
| `0x32` | `host_call` | bits 47..42 call kind, 41..0 callback entity | receiver cell; key cell; the count of argument cells as one word; the argument cells |
| `0x33` | `host_return` | bits 47..42 flags, 41..0 callback entity | the result cell, unless bit 1 or 2 is set |
| `0x34` | `host_enter` | bits 7..0 entry kind, 15..8 flags | callee cell; receiver cell; the count of argument cells as one word; the argument cells |
| `0x35` | `host_exit` | bits 7..0 flags | the result cell, unless bit 1 is set |
| `0x36` | `host_buffer` | bits 47..42 flags, 41..0 buffer entity | offset; length; then, by flag: 0 the blob number of the new bytes (the blob is exactly `length` bytes), 1 the bytes themselves in `ceil(length / 8)` words, padded with zeros, only when `length` is at most 64, 2 one word, the reason (1 to 10, as for a `not kept` cell), and no bytes: a *mark* that says what range of the buffer the stream does not hold. The three words offset, length and the reason or blob number are raw words, not cells |
| `0x37` | `host_settle` | bit 0 set when rejected | promise cell; value cell |
| `0x38` | `host_callback` | bits 15..0 callback kind | see below |
| `0x39` | `host_read` | bits 7..0 read kind, 15..8 flags | see below |
| `0x3a` | `host_label` | bits 7..0 label kind | name cell |
| `0x3b` | `host_write` | bits 7..0 write kind | see below |
| `0x3c` | `host_get` | bits 7..0 read kind | kinds 1 to 4: holder cell; key cell; result cell. Kind 5: the name of the API function as a string cell; holder cell; result cell |
| `0x3d` | `host_more` | bits 7..0 the kind of the record it continues | the next words of that record, see below |
| `0x3e` | `host_place` | the number of a place in the page's code | light streams only, see [The light stream](#the-light-stream) |

A word that is not a cell is a *raw word*, written above as a number or a count.
The `count` of a record (the count of argument cells of `host_call` and
`host_enter`, the count of cells of kind 14 of `host_callback`) is the number of
cells the record holds, and is the same whether the record is one or continued.

A record of the stream never has more than 255 words. A record of kinds `0x30`
to `0x3c` that has more is *continued*: its first 255 words stand in the record
and the rest in `host_more` records of 255 words each, the last holding what is
left, directly after it. The payload of a `host_more` is the kind of the record
it continues. A reader joins the words of a record and of the `host_more` records
after it before it reads the record, and skips the records of other kinds that
stand between them (a checkpoint, the words of a blob). It reports the stream as
incomplete when a `host_more` follows no record of its kind, or follows one whose
words did not reach a multiple of 255. A record is never cut, and a `not kept`
cell of reason 3 never stands in a record: a long list of arguments, or a long
`host_slots` item, costs records, not information.

**`host_call`.** Call kinds are V8's: 1 constructor, 2 operation (a function
call), 3 attribute get, 4 attribute set, 5 indexed query, 6 indexed getter, 7
indexed descriptor, 8 indexed setter, 9 indexed definer, 10 indexed deleter, 11
named query, 12 named getter, 13 named descriptor, 14 named setter, 15 named
definer, 16 named deleter, 17 enumerator, for names and for numbers: V8 asks for the
numbers first, and only the array it gets tells which. The interceptor fast paths that
V8 would take instead, `--fast-api-indexof` and `--fast-api-iterable-to-list`,
have kinds 18 (indexed index-of: the value, the start and the end index as
arguments) and 19 (indexed iterable-to-list, no arguments); coverage needs both
flags off, so a recording that covers has none. The receiver is `this`. The key
is the property name for a named kind, an `int` for an indexed kind, the new
target for a constructor, `undefined` otherwise. The arguments are those of an
operation or constructor, and for a setter, definer or interceptor setter the
value; nothing for the others. A definer has the value, the getter and the
setter as cells, `undefined` for none, and an `int` cell of descriptor flags (as
for `host_write` kind 3). A `host_call` is followed by every record the call
causes, then by its `host_return`, which names the same callback. A callback
that V8 installed itself, such as the accessors of its own objects and the
functions of the `WebAssembly` namespace, is the page's own business and is not
a crossing; the embedder's callbacks that V8 reaches through them are.

`host_return` flags: bit 0 the callback threw and the cell is the exception; bit
1 the embedder terminated execution; bit 2 an interceptor declined (V8 goes on
with the ordinary lookup, and there is no cell); bit 3 the callback changed a
buffer an argument or its receiver named (its `host_buffer` records stand
before this record). For anything else the cell is what the callback set as its
return value, `undefined` when it set none. For an interceptor that sets or
defines (call kinds 8, 9, 14 and 15) V8 has put `true` in the return value
before the callback runs, so the cell is `true` unless the callback set another
value, and `false` says the write failed.

**`host_enter`.** Entry kinds: 1 call, 2 construct, 3 run a script, 4 run the
microtasks. Flag bit 0 is set only on a microtask run, when V8 ran
it as the last embedder call returned, with no call of the embedder asking; an
entry that the callbacks of that run make into page code has it clear. The callee is a function; a
script is its top-level function; a microtask run has `undefined`. The receiver
is `this`, or the new target of a construct. The arguments are those of the
call. The page's code then runs and the stream goes on with whatever it
records; the entry ends at `host_exit`, flag bit 0 when it ended with an
exception the embedder receives (the cell), bit 1 when execution was
terminated, else the cell is the result. A result is a value the page made:
a first crossing from the page, as for the arguments of a call.

**`host_settle`.** The embedder resolved or rejected a promise through the V8
API. The value is a first crossing towards the page. A promise V8 settles for
itself is not a crossing.

**`host_callback`.** The callback kinds, with their words:

| Kind | Callback | Words |
| --- | --- | --- |
| 1 | code generation from strings (`eval`, `Function`) | the source cell; 1 or 0 as an `int` cell for allowed; the source cell V8 compiles instead, `undefined` when it keeps the source |
| 2 | WebAssembly code generation | the source cell; allowed |
| 3 | dynamic `import()` | the name of the importing script, the specifier, the phase as an `int` cell (0 evaluation, 1 source, 2 defer), the count of attributes as one word, the attribute keys and values as string cells, then the promise it returned as an `object` cell, or `undefined` when it returned nothing |
| 4 | `import.meta` | the object the callback filled, as an `object` cell: the first crossing of that object towards the page, after the callback returned |
| 5 | `SharedArrayBuffer` constructor enabled | enabled |
| 6 | WebAssembly module constructor override | handled; the return value cell |
| 7 | WebAssembly instance constructor override | handled; the return value cell |
| 8 | failed access check | the target as an `object` cell; the access type as an `int` cell; the exception it left pending, `undefined` for none |
| 9 | stack trace formatting (`Error.stack`) | the error as an `object` cell; the value the callback returned |
| 10 | WebAssembly custom descriptors enabled | enabled |
| 11 | WebAssembly source map | the module name as a string cell; the string it returned, `undefined` for none |
| 12 | ShadowRealm context | the object it returned, as an `object` cell, the first crossing of its global towards the page |
| 13 | `Error.isError` of an embedder object | the object as an `object` cell; the answer |
| 14 | resolution of a module request while a module is instantiated | the script ID of the module that asks as an `int` cell (-1 for a synthetic module); the index of the request in it; the phase as an `int` cell (0 evaluation, 1 source, 2 defer); the specifier as a string cell; the count of cells of the attributes array as one word, then those cells; the answer: the script ID of the module the callback returned as an `int` cell (-1 for a synthetic module), or for phase 1 the object it returned as an `object` cell |
| 15 | evaluation steps of a synthetic module | the module's name as a string cell; the promise the steps returned as an `object` cell, `undefined` for none |
| 16 | access check of an object made from a template with an access check callback | the object asked about as an `object` cell; the answer as an `int` cell, 1 allowed, 0 refused |
| 17 | near the heap limit | three `int` cells: the current limit and the limit the heap started with, in bytes, then the answer; an answer above the current limit raises it, else the process ends |

Callbacks of the embedder that only listen (messages, promise rejections,
exception propagation, uncaught exception aborts) answer nothing page code can
see, so they are not records; what the embedder then does is a crossing of its
own. Every `Isolate` function that sets or adds a callback is accounted for in
`tools/check-native-api-classification.py`: either its calls are one of the
kinds above (or a side of the embedder, as for a promise rejection), or the
callback only listens.

**`host_read`.** Read kinds:

| Kind | Read | Words |
| --- | --- | --- |
| 1 | the clock: `Date.now()`, `new Date()` | one raw word, the milliseconds as the 64 bits of a double; none when flag bit 0 says it is the value of the last clock read |
| 2 | the seed of one realm's `Math.random` | one raw word, the 64-bit seed V8 drew |
| 3 | `Atomics.wait` returned | none; flags bits 15..8 are 0 `"ok"`, 1 `"not-equal"`, 2 `"timed-out"` |
| 4 | the stack ran out: V8 threw a `RangeError`, or gave the page another answer because it was full | 12 raw words or more, see [Where the stack ran out](#where-the-stack-ran-out) |
| 5 | a limit of memory refused page code | raw words: what was refused (1 the machine had no memory for a buffer, 2 invalid array length, 3 invalid string length, 4 the heap reached its limit (the process then ends), 5 the machine had no memory for a WebAssembly memory, to make one or to grow it), then the size asked for, 0 when V8 does not know it. For 1 and 5 a third: the number of the request. The page's requests for memory of these two kinds are counted together from 1, those that were granted too. Before V8 patch `0054` there was no number, and no record of a WebAssembly memory that could not be made |
| 6 | configuration, before the first other record of kinds `0x30` to `0x3d` and again when the embedder tells V8 it changed (a stream with no outside input has none) | flags bit 8 set for a change. Five cells, one word each: locale name, time zone name, ICU version, time zone data version as string cells (`undefined` when V8 has none, always in a build without ICU), then an `int` cell that is 1 while V8 keeps the targets of weak references and finalization registries alive for the whole stream |
| 7 | a `SharedArrayBuffer` or shared Wasm memory became visible to a second agent: the embedder serialized it for another thread | the buffer as an `object` cell, then an `int` cell, the id the embedder gave it. From here the page can read bytes another agent wrote with no crossing between: the claim that the stream holds every input ends for this memory (see Coverage) |
| 8 | `Temporal.Now` | one raw word, the nanoseconds since the epoch, as a signed 64-bit integer |
| 9 | an `Atomics.waitAsync` promise was settled | flags bits 15..8 as for kind 3 (0 `"ok"`, 2 `"timed-out"`); the promise as an `object` cell |
| 10 | the operating system was asked about local time (`Date` and `Temporal` in a time zone) | flags bits 9..8 which question (0 the offset of local time from UTC, 1 the daylight saving offset, 2 the name of the time zone), bit 10 set when the time asked about is on the UTC clock; the time in milliseconds as the 64 bits of a double; then the answer as the 64 bits of a double, or for question 2 a string cell |
| 11 | crossings happened while the recorder was writing a record, or on another thread than the isolate's (the calls into a streaming compilation can), and have none | one raw word: how many since the last record of this kind. It stands before the next record of kinds `0x30` to `0x3c`. A stream that holds one is incomplete |
| 12 | V8 went on with an asynchronous WebAssembly call of the page. Only a [light stream](#webassembly-in-a-light-stream) of version 3 has it | flags bits 15..8: 0 the compilation ended, 1 the instantiation ended or was refused before it began; one raw word, the number of the call, 1 or more |

V8 keeps those targets alive so that `WeakRef.prototype.deref` always answers the
target and no finalization callback ever runs. Both are allowed outcomes, and
they stay the same in a replay, so there is nothing to record per call.

#### Where the stack ran out

How deep a page comes is no property of the page: the frames of optimized code are
smaller, and the browser has frames of its own below them. The page can tell,
because it counts its calls. So `host_read` kind 4 says where it was, in words that
mean the same whichever compiler made the running code:

| Word | Meaning |
| --- | --- |
| 0, 1 | The bytes of stack used, and in the low 32 bits of word 1 the limit in bytes. They are the machine's. The high 32 bits of word 1 are 1: words 8 and 9 count from the end of the frame, as said there |
| 2, 3 | How many functions of the page were on the stack: of JavaScript, then of WebAssembly. Inlined ones count. V8's own do not, nor does the function of V8's through which JavaScript calls WebAssembly: it has a frame only until V8 has made code for the call |
| 4 | A digest of where each of them stood. The number of a script is not in it |
| 5, 6, 7 | The place in the innermost one, in the words of [`host_place`](#the-light-stream): the entry of the function (offset 0) when that found no room for its own frame. All 0 when no code of the page is on the stack |
| 8 | The bytes that were left below the frame of that function, signed. The frame ends before what the function pushed for the call it was in, so the arguments of the call are among these bytes. Less than 0 when the function found no room itself |
| 9 | The bytes from the same place to where V8 found no more room |
| 10 | A digest of the variables of the innermost function of JavaScript: its `this`, its contexts, its parameters and its registers, one level deep, by the values that the page can read |
| 11 and on | Which of them are in the digest: bit n % 64 of word 11 + n / 64 for the variable n, in that order. Optimized code keeps only those that the function still reads |

The last words are for the functions of V8's own that need room, such as
`Math.max(...list)`, `String.fromCharCode.apply(null, bytes)` and `JSON.stringify` of
something deep. The page may have made the same call from the same place many
times, with as many functions below, and only the values tell the one that had no
room. How far V8 came in it follows from word 8. The page sees that when V8 called it on
the way, or when it makes the same call with one argument more each time until V8 has no
room for them.

A `SyntaxError` of a regular expression that V8 had no stack to read, and a text of
an error that the page's own `Error.prepareStackTrace` did not make because the
stack was full, have this record too.

Before V8 patch `0054` the record had the words 0 and 1, and in a light stream word 2.
It was then not told which call of V8's own ran out, functions of WebAssembly were in no
count, and V8's own through which JavaScript calls them counted where they had a frame.

Development builds, never a released one, had words 8 and 9 from below what the function
had pushed. The high 32 bits of their word 1 are 0, and how much was pushed is not in the
recording. `reb-replay` refuses such a recording at the first full stack in one of V8's own
functions, and says that a development build made it.

**`host_write`.** The embedder changed an entity through the V8 API, after the
entity crossed. Write kinds and their words, every cell after the target a
first crossing towards the page: 1 set a property (target, key, value), 2 create
a data property (target, key, value), 3 define a property (target, key, value,
getter, setter, and an `int` cell of flags: bit 0 has value, 1 has getter, 2 has
setter, 3 writable, 4 enumerable, 5 configurable, 6 has writable, 7 has
enumerable, 8 has configurable), 4 delete (target, key), 5 set the prototype
(target, prototype), 6 seal or freeze (target, 1 or 2 as an `int` cell), 7 set a
private property (target, key, value), 8 map set (target, key, value), 9 map
delete (target, key), 10 map clear (target), 11 set add (target, value), 12 set
delete (target, value), 13 set clear (target), 14 any other V8 API function that
changes the page (the name of the function as a string cell, `Class::Method`;
then the target; then up to two cells; see below), 15 set an accessor property
(target, key, getter, setter, attributes as an `int` cell), 16 set a native data
property and 17 set a lazy data property (target, key, attributes as an `int`
cell, then the entities of the getter and the setter as `int` cells, 0 for none:
they are callbacks of call kind 3 and 4, which page code reaches as `host_call`),
18 detach an `ArrayBuffer` (the buffer, then the detach key as a cell when the
embedder gave one). Kind 18 is written when the buffer went, never for a key
that did not match, and a buffer the page made that the embedder reaches only by
this call (a value it was handed in a callback) becomes an entity with no content
at that record. A key is a string, an `int` or a symbol. Writes to an object that has not
crossed are not records: its content is written when it first crosses. From V8
patch `0046` on, `host_write` records that stand right after the group of a
crossing towards the page add what an entity record does not say:

- **what the embedder put on a host object before the page got it.** `ImageData`
  gets its `data` that way, while its wrapper is made. Each property the embedder
  set, defined or deleted has one record, in the order of the first change, with
  what is there as the object crosses: kind 3 for a value, 15 for an accessor, 4
  for one that is gone. The key is always a string or a symbol. A changed prototype
  is kind 5, and a seal or a freeze comes last, as kind 6. A native or lazy data
  property (kinds 16 and 17) that no one read yet has a `not kept` cell of reason 4
  for its value. Private properties, which no page can read, and prototypes are left
  out. An object the page never gets this way has no record, so none of those the
  embedder makes with a window does;
- **that an object is sealed or frozen**, as a kind 6 record, for an ordinary
  object, array, error, `Map`, `Set`, regular expression or boxed primitive.
  `navigator.languages` is such an array.

From V8 patch `0051` on, they also say:

- **what an array, a `Map`, a `Set`, a regular expression, a boxed primitive or a
  `Date` has besides its content**: one record for each own property the entity
  does not say, kind 3 or 15 as above. The answer of `RegExp.prototype.exec` that a
  page posts to a worker is an array with `index`, `input` and `groups`. A property the
  entity does say (an element, `length`, `lastIndex`) has a record only when its
  attributes are not the usual ones. That one is kind 3 with `undefined` for the
  value and bit 0 of the flags clear, as an embedder writes that changes attributes alone;
- **a prototype the embedder chose** for one of these, for an ordinary object or for
  an error, as kind 5, with `null` for an object that has none;
- **the `stack` of a host object**. The browser captures it for each `DOMException`
  it throws, before the page has the object. It is a kind 14 record named
  `Exception::CaptureStackTrace` with the target and then one cell, the text as the
  `stack` of an [error](#entities) has it.

From V8 patch `0053` on, they also say what an ordinary object has from its first
getter or setter function on, kind 15 and 3 as [above](#entities).

For one object the order is properties, prototype, seal or freeze.

A stream of v0.6.1 has none of these: the page read something there that the stream
does not hold. Only flag bit 5 and, for an object with a prototype of its own, bit 6 say so.

An array's elements written by index are kind 1 with an `int` key. Objects an
embedder template instantiates onto a global that crossed (`Context::New` and
`FromSnapshot` over that global) are kind 14 with the global as target.

Kind 14 names, with the cells after the target: `Exception::CaptureStackTrace`
(none, or the text for an object that had its stack before it crossed),
`Function::SetName` (the name),
`Promise::Then` and `Promise::Catch` (the reaction functions), `Proxy::Revoke`,
`Module::SetSyntheticModuleExport` (the target is the module's name as a string
cell; the export name; the value; from V8 patch `0053` on, and before it only the
`host_callback` of kind 15 says that such a module ran), `ArrayBuffer::SetDetachKey` (the key), and
the writes of a context to its global: `Context::SetSecurityToken` (the token),
`UseDefaultSecurityToken`, `DetachGlobal`, `DeepFreeze`,
`AllowCodeGenerationFromStrings` (the flag), `SetErrorMessageForCodeGenerationFromStrings`
and `SetErrorMessageForWasmCodeGeneration` (the message). Two inputs of the page
that no object of it receives have `undefined` for the target. The first,
`MicrotaskQueue::EnqueueMicrotask`, puts work in the queue: a function as a
cell, or the entity of the embedder's callback as an `int` cell, followed by the
data as a cell when the callback has data. What a callback does when it runs is
recorded where it does it, on the embedder's side, as an entry or a write. The
second is the calls into a streaming compilation, which start with an `int`
cell, a counter that ties the calls of one compilation together (1 for the first
compilation of the stream that gets a call, 2 for the next; never an address; in
a light stream of version 3 the number of the page's
[call](#webassembly-in-a-light-stream)):
`WasmStreaming::OnBytesReceived` (then the bytes as one string cell, a code unit
per byte), `Finish`, `Abort` (then the exception as a cell, none when the
page's promise stays pending), `SetUrl` (then the URL as a string cell) and
`SetHasCompiledModuleBytes`. `WasmModuleCompilation::Finish` has no number and
no cells: its bytes had no isolate until then and are in the record of the
module.

**`host_get`.** The embedder read a property of an entity through the V8 API and
got an object that is not an entity yet. The object becomes one now, as a first
crossing from the page, so that the embedder can give it back later as the same
entity. Read kinds: 1 get by key, 2 get by index (the key is an `int` cell), 3
get a private property, 4 get the prototype (the key is `undefined`), 5 any other
V8 API function that returns an object (the name of the function as a string cell,
`Class::Method`; the holder; the result). Kind 5 covers `Object::GetOwnPropertyDescriptor`
(the descriptor object), the element of the array `Object::GetPropertyNames`,
`GetOwnPropertyNames` and `PreviewEntries` return that is a symbol, the
elements of `Array::Iterate` (kind 2 with the index), of `Map::AsArray` and of
`Set::AsArray`, `Map::Get`, `Object::FindInstanceInPrototypeChain`,
`GetRealNamedProperty`, `GetRealNamedPropertyInPrototypeChain`,
`Context::Global`, `Context::GetSecurityToken`, `Function::GetBoundFunction`,
`Promise::Result`, `Proxy::GetTarget`, `Proxy::GetHandler`,
`ArrayBufferView::Buffer`, `WasmMemoryObject::Buffer` and
`Module::GetModuleNamespace`. The holder is an `object` cell, except for the two
functions that belong to no object of the page: `Context::Global` (a context is
no object the page can hold) and `Module::GetModuleNamespace` (a module record
is none either). Those two have `undefined` as the holder, as `host_write`
kind 14 has for the inputs that no object of the page receives. A reader accepts
`undefined` as the holder of kind 5 and nowhere else: kinds 1 to 4 have an
object. A symbol the page made has an entity too, so the embedder can give it
back as itself.

**`host_label`.** Names what the embedder says it is doing, for the reader of the
stream. A label stands directly before the `host_enter` or `host_settle` it
describes, and never changes what the page sees. Kinds: 1 the task (its name),
2 an event (its type), 3 a timer, 4 a message, 5 a promise settled by a web
API (the API's name).

### Answering from a stream

A test or a replay installs a `v8::NativeInputSource` (`v8::SetNativeInputSource`).
Where V8 reads the machine (the clock, the random seed, how an `Atomics.wait`
ends, the local time offset and daylight saving offset, `Temporal.Now`) the
source may give the answer and V8 records it as it records a machine answer.
Everything else a replay answers by itself: it plays the embedder's calls and
writes from the stream at the places the stream has them, and answers the
page's calls, V8's questions and the callbacks the stream names with the
recorded result. The name of the time zone is recorded (`host_read` kind 10,
question 2) and cannot be given by a source.

`v8::AppendNativeHostLabel` writes a `host_label`. A label is for the reader of
the stream and changes nothing the page sees.

### Coverage and what is not recorded

Coverage bit 2, the value 4 (`kCoversHostInputs`; bit 0 is the value 1,
JavaScript, and bit 1 the value 2, Wasm), says every crossing in the first
table is recorded. It is set only when the flags in force keep it true:
`--reb-recording` on (a light stream has its own rule, below), and TurboFan, Maglev, `--turbo-fast-api-calls`,
`--fast-api-indexof`, `--fast-api-iterable-to-list` and the Wasm fast API off,
since a compiled call to the embedder would not pass the observers. The
observers sit where V8 calls the embedder or the machine. The embedder's side
is tracked: a function V8 implements itself is on the page's side, and the
callbacks V8 calls directly run on the embedder's side, so what they do to the
page is a crossing. They are the message listeners, the promise rejection
callback, the promise hook, the exception propagation callback, the array
buffer detach callback, microtask callbacks, the callbacks run when microtasks
complete and when a call completes. An interrupt callback may not re-enter the
isolate (`Isolate::RequestInterrupt`), so it cannot reach a page object.
The functions V8 builds with its own API calls, such as the `WebAssembly`
constructors and methods, are V8's: V8 knows them by their address, or for the
ones the snapshot makes before any flag is read, by a private symbol it gives
them as their data. They are not crossings, and the stream has no `host_call`
for them. The same holds for the embedder's own `Map` and `Set` API calls
(`get`, `set`, `has`, `delete`, `add`): V8 runs its builtin for them, which runs
no page code, so the stream has no `host_enter` for the builtin. A `Map` or
`Set` that the embedder made and has not handed over is defined with its
entries when it first crosses, not empty before them.

**When a stream holds every input.** A stream whose coverage has the value 4
and that has none of the following marks holds every input of the page it ran.
Each mark is the stream saying where an input was not kept, so a stream with
one is still whole everywhere else:

- a `not kept` cell (tag `0x0d`, any reason) in a record of kind `0x30` to
  `0x3c`. One is no mark: reason 6 for the data of a microtask callback, the cell
  after the callback's `int` cell in a `host_write` of kind 14 with no target.
  That object goes back to the embedder and never to the page;
- an `entity` record with flag bit 6 (content of a kind this contract does not
  describe);
- an `entity` record with flag bit 5 (own properties that are not in the stream);
- a `host_buffer` record with flag 2 (a range or buffer not held, reasons 1, 9
  and 10);
- a `host_read` of kind 7 (shared memory became visible to a second agent: the
  claim ends for that memory);
- a `host_read` of kind 11 (a crossing was dropped while the recorder was
  writing, with the count).

A reader that wants one answer says "every input held" only when the coverage
value is 4 and none of the six exists, the stream is not cut (a `host_more`
record with no predecessor, or after a record whose length is not a multiple of
255, is one), and it has no gap in its sequence.

**Every public class, method and callback is classified.**
`tools/check-native-api-classification.py` reads every public class of the
pinned headers (`include/v8*.h`) in the native V8 job and fails on a class that
is neither classified method by method nor named with the reason nothing in it
reaches a page. For the classes that do reach a page (`Object`, `Value` and the
primitives, `Function`, `Promise`, `Context`, the buffers and typed arrays,
`Script`, `Module`, `Exception`, `Template`, `Isolate` and the rest) it counts
every overload of every public method, and each is one of:

- *recorded*: a hook named `Class::Method` that the method's own definition
  holds (or that an overload it calls holds; a hook elsewhere in the file does
  not count), an entry (`host_enter`), memory compared at each crossing, a
  settle, or a detach;
- *unobservable by page code*: a scalar, or a slot only the embedder can write.
  A const method that returns a scalar is unobservable by its signature. A
  method that returns an object of the page may not be here;
- *a new object*: made by the embedder and not held by the page, such as
  `Array::New`. Its content is recorded when it first crosses.

For `Isolate` it also requires a row for every method that registers a callback
(a name or parameter with Callback, Handler, Hook, Listener, Function,
Recorder, Logger or Delegate), and checks the function that invokes the
callback: it records it as a `host_callback` of the kind the row names, or runs
it on the embedder's side, or the row says why the callback is inert. Each hook
the script relies on is checked in the body of the function that holds it, so
one that is deleted or moved fails the job. The classification found the
embedder's calls `RegExp::Exec`, `Exception::CaptureStackTrace`,
`Isolate::InstallConditionalFeatures` (write, kind 14) and
`Module::GetModuleNamespace`, `WasmMemoryObject::Buffer` (read, kind 5) with no
record, and they are recorded now.

A value that was not kept is a `not kept` cell, not a silence. What page code
can still be told without a record of its own is limited to the following.

1. **The order of racing accesses to shared memory.** Two agents that read and
   write the same `SharedArrayBuffer` or shared Wasm memory without a call
   between them leave no crossing to put a record at. A `host_read` of kind 7
   stands where such a buffer first becomes visible to a second agent, so a
   stream without one has no such race, and it ends the claim for that memory.
   Writes by other agents are written at the next crossing that compares the
   buffer, not where they happened. This can never be recorded without
   recording every access of every agent.
2. **Content of an object of a kind this contract does not describe**, which
   crosses towards the page: a `WeakMap`, `WeakSet`, `WeakRef`, a module
   namespace, a Wasm object other than a memory, a module or an instance, a
   generator and
   the like (flag bit 6, with V8's instance type), a property that V8 or the
   embedder answers itself, other than the `stack` of an error (reason 4; before V8 patch
   `0053` also one with a getter or a setter function), and a proxy (reason 5). A `Map`, a `Set`, a regular expression
   and a boxed primitive are described. A later version can describe more kinds.
3. **The own data properties of a host object or of a function the embedder
   made, at its first crossing.** Flag bit 3 says no content was recorded. The
   accessors and interceptors of a host object are the embedder's and answer as
   `host_call`. What the embedder put on a host object before it crossed is in the
   stream from V8 patch `0046` on (see `host_write`), and its `stack` from `0051` on, and
   not before; for a function it is not. Nor is what the embedder puts later on an object that the page reached
   without a crossing, through a data property of the global.
4. **The bytes of a `WasmModuleCompilation` before `Finish`**, which has no
   isolate until then. They are in the record of the module.
5. **How long** a callback, a task or a timer took. Only the order is recorded.
6. **Settings the embedder makes on the isolate** (the stack limit, whether
   `Atomics.wait` is allowed, the microtask policy and the like) and **the
   content of a snapshot**. A context made with `Context::FromSnapshot` starts
   with the objects the snapshot holds; the stream names neither the snapshot nor
   those objects until one crosses. A replay must make the same settings and
   load the same snapshot. An isolate that builds a snapshot records nothing.
7. **Edits that a debugger makes through V8's internal debug interface**:
   `Debugger.setVariableValue`, `setScriptSource` (live edit) and
   `restartFrame` change variables, code and frames of the page and are not
   recorded. What an inspector client evaluates is recorded: it runs as a call
   into the page (`host_enter`), through `Script::Run` or `Execution::Call`,
   and compiles through the ordinary compiler, so its source is recorded like
   any script's. A stream of a session in which a debugger edited the page is
   not complete in this one respect, and the stream does not say that it was.
8. **When the garbage collector runs.** `WeakRef`, `FinalizationRegistry` and
   `Isolate::ClearKeptObjects` make collection visible to the page; the stream
   does not claim to reproduce it.

A Wasm stack that suspends (JSPI) resumes in the microtask that runs the reaction
of the promise it waits on. That promise is settled by the embedder
(`host_settle`) or by page code, and the microtask is an entry of kind 4 of its
own, so no crossing is hidden by the switch of stacks; V8 refuses to suspend
across a frame of the embedder, so the nesting of `host_call` records holds.

Through the first the page can learn something that no record holds, and the
stream cannot say where. Through the second and third it learns content that
the stream marks where it happens and does not hold. The fourth loses nothing
the page can read, and the fifth is not something the page can read. The sixth
and seventh are decisions of the embedder that no record names, and the eighth
is nondeterminism the recording does not claim to reproduce. Nothing else the
page learns from outside is missing: it is one of the crossings in the first
table. The text of `Error.stack` of an error the embedder made is formatted by
the stack trace callback (kind 9), which is a record.

### Example

A page reads `document.cookie`, an attribute get (call kind 3) of an
accessor the embedder installed, and receives `"a=1"`. Nothing crossed before,
so the callback and the receiver are defined first. The receiver crosses from
the page, so its content is not recorded (flag bit 3, 8).

```text
host_entity  payload 1   descriptor 0x0c_00_000000000003  name "get cookie"      callback 1, serves kind 3
host_entity  payload 2   descriptor 0x01_0a_000000000000  name "Document"        host object 2, embedder fields (2) and no content (8)
host_call    payload kind 3, callback 1:  object(kind 1, 2)   "cookie" (short string)   0
host_return  payload callback 1:          "a=1" (short string)
```

The words of the short string `"a=1"` are `0x13` in bits 63..56 and `61 3d 31` in the low three bytes of the data (`0x13_00_00_00_00_31_3d_61`).

## The light stream

Seven owned pages have been recorded in a real browser (v0.6.1, version 2), and no
stream of them lost a word. Six hold every input, one of them with a dedicated
worker, whose stream followed these rules. The seventh compiles Wasm: its
promises were settled with a `WebAssembly.Module` and an `Instance`, which
version 2 cannot name, so it reads as not holding every input. Version 3 names
them; it has run in V8's own tests and in no browser yet. All seven have been
[replayed](../docs/product/replay-tool-v1.md#a-light-recording). The measurements
below are from V8's own tests.

A light stream is what V8 writes with `--js-flags=--reb-recording-inputs`, which
a session gets from `light_recording`. It holds what came into the page's code
from outside and none of the steps the code took. With the same inputs the same
code takes the same steps, so a *replay* (the page's scripts run again in the
same browser build, with every outside answer taken from the stream) can add the
steps later. V8 therefore keeps every compiler, and the page runs near its own
speed while it is recorded.

**It says that it is one.** The version in `stream_begin` is 2 or 3 and the
coverage is exactly 4 (outside inputs, and neither JavaScript nor Wasm). Version 3
adds [WebAssembly](#webassembly-in-a-light-stream) to version 2 and changes
nothing else. A reader of version 1 refuses the first record, so it can never show such a stream as a
thread in which nothing ran. `--reb-recording` together with
`--reb-recording-inputs` writes a stream of version 1, unchanged.
A fixed sample of a version 1 stream of an owned test program
(`apps/origin-trace-backend/src/recording_stream/tests/vectors/v8-version1-stream.words`)
is compared byte for byte with what V8 writes in CI, its clock readings and the
digest of the recorder's sources set to 0.

**What it holds.** The common records except `task_begin` and `task_end`, the
records of [Outside inputs](#outside-inputs), `js_script`, and `host_place`. It
never holds a decision (a branch word of 1, which holds none, can stand
anywhere), an entry word, `js_function` to `js_uncovered` (`0x10` to `0x16`) or
a Wasm record (`0x20` to `0x2b`), but for `wasm_module` (`0x20`) in version 3. A
reader refuses a light stream with one of them: it is not what it says it is.

**The scripts.** `js_script` and its text (the layout of
[JavaScript](#javascript)) stand in a light stream before the first record that
names the script, and at the latest when one of these happens:

- the embedder compiles it (a script, a module, or a function from strings);
- a function of it crosses to the embedder;
- a call of the embedder is made from it (`host_place`).

Each script ID has one, and the records can stand between the `entity` records
of one group without ending it. The text a page compiles itself (`eval`,
`new Function`) and that does none of the three has no record: a replay's page
compiles it again from strings it already has.

**Script IDs are labels.** V8 may answer a text it has compiled before from its
cache, with the script it already has. Full recording does not use that cache.
So one script ID of a light stream can stand for several scripts of the replay,
never the other way round: a replay maps each of its scripts to the light
stream's script with the same text (by digest), name and origin.

**`host_place`: the check that a replay took the same path.** Two runs that go
through different branches and then make the same calls with the same values
write the same inputs. So a light stream also says *from where* in the page's
code each call of the embedder was made. The payload is the number of the place,
and the record stands only when the place differs from that of the call before:

| Words | Meaning |
| --- | --- |
| three | A place named for the first time. Its number is one more than the last new one (the first is 1). The words are: script ID, with the kind of code in bits 63..32 (1 JavaScript, 2 Wasm); the function in bits 31..0 (V8's function literal ID, or the Wasm function index) with the instruction's offset in bits 63..32; and the function's start in the script's source (0 in Wasm). |
| none | A place the stream named before, or 0: no code of the page is on the stack. |

It stands before the `host_call` it belongs to, and before the entity records of
that call, and before the `host_read` of kind 4 of a stack overflow. The place in
force at the start of a stream is 0. The instruction is that of the innermost
function of the page, the one a compiler may have inlined included, so it is the
same whichever compiler made the running code. Its offset is the one the bytecode
has without `--reb-recording`: full recording puts one instruction of 6 bytes at
the start of every function, and V8 takes those off again before it answers
through the API below. A call at the entry of a function (a stack check) has
offset 0, and an instruction with a `Wide` or `ExtraWide` prefix is named by the
instruction and not by its prefix, except at offset 0.

What it cannot see: a difference in the path that changes neither the place nor
the values of any later call. A replay that agrees on every call and every place
has shown that and nothing more.

**Stack overflow.** Optimized code has smaller frames, so the same page
overflows at another depth in each compiler, and in the replay. A replay has more
room and throws where the record says that the
[stack ran out](#where-the-stack-ran-out).

**How a replay asks.** A `v8::NativeInputSource` whose `ChecksCallPlaces()` is
true is told each place through `ObserveCallPlace(const NativeCallPlace&)`, right
before the call is recorded, whatever flag V8 runs with. The `NativeCallPlace`
has the kind, script ID, function, offset and start of the table above. It
changes nothing in the stream.

**Coverage.** Bit 2 is set for a light stream while the flags in force keep it
true: `--turbo-fast-api-calls`, `--fast-api-indexof`,
`--fast-api-iterable-to-list` and the Wasm fast API are off, which
`--reb-recording-inputs` sees to, and any tier may be on. V8 invalidates its
`NoProfiling` protector when the isolate starts, because code compiled under it
calls the embedder without passing the observers. The marks that end the claim
are those of [Coverage and what is not recorded](#coverage-and-what-is-not-recorded).

**What a light stream does not cover.** None of these leaves a mark, because V8
cannot see them happen in optimized code:

- the bits of a NaN that Wasm or JavaScript computes, and the results of relaxed
  SIMD: the specification lets each compiler choose. In JavaScript these are the
  sign and the payload that a typed array or a `DataView` shows of `-x`, of
  `+undefined`, or of a signalling NaN that was read from one and written to
  another. `Number.isNaN`, comparisons and texts are the same for all of them;
- what `f.arguments` and `f.caller.arguments` say of a function that is running and
  has written to a parameter since it was called: V8's compilers show the value
  that was passed, or the one that the parameter has now;
- the instruction at which an interrupt of the embedder ran or execution was
  terminated;
- racing accesses to memory shared with another thread. The stream marks the
  moment the memory is shared (`host_read` kind 7) and the claim ends there;
- where a microtask of the embedder ends: `task_end` is not in a light stream. A
  replay takes what the embedder did as part of it until page code runs that was
  behind it in the queue.

Workers have streams of their own by the same rules.

**What a page can still time.** A call of the embedder takes longer while it is
recorded, and more so with the size of the values that cross and of the buffers the
embedder holds; the first call from a place, and the compilation of a script (its text is written then),
take longer once; and a stack overflow takes time that grows with its depth.
Ordinary code between those is not slowed. A page can also see that weakly held
objects are never released: as in a complete recording, V8 keeps the target of
every `WeakRef` alive, so `deref` always answers it, and no callback of a
`FinalizationRegistry` ever runs.

`test/cctest/test-reb-light-recording.cc` prints the cost of each run in CI. With
every compiler on, on the x64 runner (V8's test build with its internal checks on,
no page, no DOM and no recorder process, so real times differ):

| Workload | Without recording | Light | Complete | Light stream | Complete stream |
| --- | --- | --- | --- | --- | --- |
| calls between the page's functions | 1.35 ms | 1.32 ms (0.98x) | 84 ms (62x) | 360 B | 2.4 MB |
| arithmetic in loops | 7.9 ms | 7.9 ms (1.00x) | 29 ms (3.7x) | 376 B | 180 KB |
| builtins with callbacks | 8.3 ms | 7.4 ms (0.89x) | 293 ms (35x) | 488 B | 4.8 MB |
| a small interpreter in JavaScript | 3.0 ms | 3.2 ms (1.07x) | 15 ms (5.2x) | 1.6 KB | 94 KB |
| 50,000 calls of an empty browser function | 2.2 ms | 15 ms (7.1x) | 17 ms (7.9x) | 2.8 MB | 3.2 MB |
| 50,000 reads of the clock | 7.7 ms | 8.8 ms (1.15x) | 11 ms (1.5x) | 400 KB | 825 KB |

So a call of the embedder costs about 0.3 µs more for a call with small values, and a
read of the clock about 20 ns. The row of the calls is from a run with V8 patch
`0049`, which took the allocations out of a recorded call (0.7 µs before it). It costs
more with large values, whose content is
stored, or while the embedder holds a large buffer, because each call compares every
byte of the ranges it was given; no test measures either. The last-but-one row has
the worst ratio for a call with small values: the function called does nothing. The place of a call is 5 to 10 ns of it in compiled JavaScript and
about 45 ns in the interpreter, because V8 remembers the place by return address;
in Wasm the stack is walked each time, about 0.45 µs. The test fails when one of
the first four rows is more than 1.5 times slower than without recording on x64.

The cost does not grow with the number of objects that crossed, apart from the
processor's caches. `test/cctest/test-reb-recording-cost.cc` prints it for objects an
embedder makes the way a browser makes its elements, all as clones of one: about 0.4 µs
a call with one of 100 or 2,000 of them, 0.5 µs with one of 40,000. Before patch `0049`
the clones shared the identity hash of their source and with it one chain in the table
of entities, so among 40,000 `div`s a read of `id` took 85 µs, and takes 1 µs with the
patch. What a page in a real browser pays is in
[twin runs](../tools/twin_runs/README.md#measure-what-a-call-into-the-browser-costs).

**The page may wait.** A thread of a light recording waits for room as a thread
of a complete one does, for the same bounded time ([Shared ring](#shared-ring)).
A stream with steps left out can still be read up to its gap; a replay cannot go
past one lost input, because everything the page does after it can depend on it.
So a lost input is worth a wait. There are few words to store, so waits are rare.

**Whole.** Conditions 1, 2, 4 and 5 of [Complete](#complete) hold for a light
stream as they stand. Condition 3 becomes: version 2 or 3, coverage exactly 4, no
`js_script` without its text, and every `checkpoint` and `stream_end` names its
own index. A light stream that meets them is never *whole*, because its steps are
not in it. Its best verdict is `inputs_complete`, and only when it also has none
of the marks; the step reads refuse it and name the replay.
`reb-recording-verify` does not decode, but it does find the marks: it knows
which words of an outside input record are raw, so every other word is a cell.
With no mark in any light stream it says `INPUTS ONLY, STEPS NOT RECORDED`,
writes `"inputs_only": true` beside `"complete": false`, and exits with 3. With
one, it lists for that stream under `not_held` what is missing (the reason's
name, `content_not_described`, `own_properties_not_kept`, `shared_memory` or
`crossings_dropped`), the kind of record, the count and the first word, says
`NOT COMPLETE` and exits with 1. The report has `"inputs_checked": true`.
For every stream, light or not, it writes `"ended_in_page_code"`: true when the
process went away (`producer_gone`) and the last `host_enter` has no `host_exit`,
so that the page's code was running. That is a fact about the end and changes no
verdict ([what it means](capture-completeness-v1.md)).

### WebAssembly in a light stream

Version 3 has this. V8 settles the promises of `WebAssembly.compile`,
`compileStreaming`, `instantiate` and `instantiateStreaming` through the
embedder, so the `Module` or `Instance` a page waited for crosses as an input. A
replay needs to know which one it is, and to have its bytes.

**Which one.** The page's calls of those four functions are numbered from 1, in the
order the page makes them, also a call that V8 refuses. The same page makes the
same calls in a replay, and V8 makes the module and the instance again from the
page's own bytes and imports: the number of the call is the whole name. So the
extra cells of such an entity (kind 10, flag bit 3) are all `int` cells: 1 for a
module or 2 for an instance, the number of the `wasm_module` record, and the
number of the call. An instance has no number and no record of its own. A
`wasm_module` record stands before the first group that names the module, once
for each module (V8 shares one between calls that compile the same bytes), with
its SHA-256 and length.

**When.** Two calls can end in another order than they were made. A `host_read` of
kind 12 stands where V8 went on with a call: for a compilation, and again for the
instantiation that followed it. It stands right before the `host_settle` it leads
to, and an entity names only the call of the last such record. `instantiate` of
bytes has two: the first settles a promise of V8's own with the module, the second
the page's with both objects. `instantiateStreaming` has two as well, and V8 goes
from the first straight into the instantiation, so only the second leads to a
settle.
Where an instantiation runs the page's code (the getters of the imports, a start
function), the calls that code makes stand between the two records. That code is
entered by V8 for the page and not by the embedder, so there is no `host_enter`.
Where V8 settles or runs something for the call without the embedder, there is no
record either: the same call does it again.

**Its bytes.** The blob number of the `wasm_module` record says where they are:

| The module | Blob | Where a replay has the bytes |
| --- | --- | --- |
| the page compiled a buffer | 0 | in the page: what was fetched crossed as a buffer |
| the page compiled a response | 0 | in the `WasmStreaming::OnBytesReceived` records (`host_write` kind 14), whose number is that of the call, also when V8 took the module from a code cache |
| no call of the page made it: another agent posted it, or the embedder made it in another way | the bytes | in the stream: nothing else in the session is certain to hold them. The entity's call is 0 |

An entity of call 0 has three more cells, for what the embedder compiled the
module with: the name of its script (its URL, as the page reads it in
`Error.stack`; `undefined` for none), its compile-time imports as an `int` cell
(bit 0 `js-string`, 1 string constants, 2 `text-encoder`, 3 `text-decoder`, 4
JavaScript prototypes, 5 denormals disabled) and the module name of the string
constants (`undefined` when bit 1 is clear). A module that the page made and gets
back as a copy (`structuredClone`, a message to itself) also has call 0, and its
record may name no blob: the replay has it by its number. A reader refuses a
module whose first entity has call 0 and whose record names no blob.

**Not held.** An instance that no call of the page made (an embedder can hand one
in; a browser does not) cannot be named and has flag bit 6. Bytes the embedder
gave a streaming compilation on another thread are not in the stream: a
`host_read` of kind 11 counts them, and the stream does not hold every input.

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
| 40 | 4 | process ID; 0 free, `0xFFFFFFFF` retired | producer, and the recorder once, to retire a ring |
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
| 200 | 4 | threads of this producer's process that found no free ring, added with an atomic increment into the first ring the process claimed | producer |

Everything else in the header is reserved. `finished` and `drained` are stored
with release order and read with acquire order. The producer may write word `i`
only while `i < drained + capacity`.

A thread claims a free ring with one compare-and-swap of the process ID from 0,
then stores its thread ID and kind, then state 1. A thread that finds no free
ring leaves no stream; it adds 1 at offset 200 of a ring its process holds, so
that the recording says it lost a thread. A producer that gives up stores
`finished` before it stores state 3, so a recorder that reads state 3 reads the
final count next, and a stream that gave up never changes its state again: a
producer that ends after it gave up leaves state 3 where it is.

The recorder frees a ring nobody claimed with the same kind of swap, from 0 to
`0xFFFFFFFF`, before it removes the file. A page that still holds the
descriptor then fails to claim it and counts a thread without a stream, as for
a full recorder. Reading the process ID as 0 and removing the file afterwards
would let a page claim a ring that nobody reads.

A page writes the whole header of a ring it holds, so the recorder believes a
ring's process ID and thread ID only as the claim it saw first. The thread kind
it reads again on every beat while the stream is live, the one that seals it
included, because a thread can learn its kind after it claims (a worker's global
scope is made after its isolate), and it takes a value from 1 to 6 only: the
kind labels the stream and is no evidence. It takes a process ID that falls back to 0 or to the retired
value after a claim as a stream it cannot trust (`lost`). It believes `finished` only within the ring:
more than one word behind what it has stored, or further ahead than the
capacity, seals the stream as `lost` with the reason that the counters are not
believed. The recorder also expects a page to truncate its ring file: a fault
inside a mapped ring seals that one stream as `lost`, and the file's size is
checked on every beat.

A recorder that adopts rings left by a recorder that stopped sets the recorder
state to 0 and beats at once, so a producer that waited for it carries on.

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

A producer also gives up when its embedder withdraws the permission to wait.
The renderer asks `NativeProbeSink::IsCompleteRecording()` before each wait
slice, so a thread that waits for the recorder stops within one slice when the
session's configuration ends or changes, and a page cannot be held by a mode it
is no longer in. A stream V8 refuses (an isolate that recorded nothing, or whose
beginning was already lost) leaves its ring in state 3 with no word, so the
recorder can say that the thread had no stream.

### How a renderer thread gets its ring

1. The browser first tells the recorder of the renderer (`kAnnounce`: its own
   name for the process, so that the recorder lists it), then asks for its rings
   (`--reb-recorder-socket`, the session's token) as it configures it, and sends
   the descriptors in `NativeProbeClient.GrantRecordingRings` on the same
   connection right after the configuration, ahead of any navigation commit. A
   renderer that has no probe channel, and so no host and no rings, is announced
   too. One ring is large, for the main thread; the others are small, for
   workers. No page thread waits for a message in either direction. When the
   renderer ends the browser releases it, also when it was granted nothing; the
   release is sent without waiting and has no reply. The connection is
   non-blocking, so a release it cannot take now (a recorder that stopped
   reading) is counted and dropped, and every other send waits at most as long
   as a reply does. The recorder releases every owner of a connection that ends,
   so a dropped release is not a lost one. A release says whether the browser put
   a page in the process (`RenderProcessHost::IsUnused`), because Chromium keeps a
   spare renderer ready for the next navigation and only the browser can tell it
   from one that ran a page. When the session ends, every renderer that is still
   running is released this way before the connection is closed.
2. A thread claims a free ring with the compare-and-swap above as soon as its
   isolate exists (`V8Initializer::InitializeV8Common`). The main thread takes
   the largest free ring and a worker the smallest. A ring whose process ID is
   not 0 is not free: another thread claimed it, or the recorder retired it
   (`0xFFFFFFFF`). The main isolate exists before the first grant arrives and
   attaches when it does.
3. The thread's kind is set when its global scope is known: a dedicated, shared
   or service worker, a worklet or an audio worklet. It replaces the kind the
   claim stored.
4. The sink V8 writes through is the ring. Every native event the thread emits
   is also appended as an `event` record before the shared queue takes it, so
   the copy exists when the queue is full. A Wasm batch record is appended as
   its header only: the Wasm records of the stream hold the rest. An event with
   no sequence number (0: its stream has ended and no successor is bound), and
   one the sink turns away before the queue (the sink counts it, in the
   stream's refused records), is in no stream and is not copied.
5. When the isolate is destroyed the thread appends `stream_end` with reason 1,
   detaches the sink, stores what V8 discarded since the stream ended or gave up
   in the header's `discarded` field, and stores state 2 (a stream that gave up
   stays in state 3).
6. A thread that finds no free ring adds 1 at offset 200 of a ring its process
   holds and, once, asks the browser for more with
   `NativeProbeHost.RequestRecordingRings`. The same request is made when four
   or fewer free rings remain, and not again until new rings arrive. A thread
   that finds none before any thread of its process has claimed a ring (a worker
   that starts before the first grant arrives) has no ring to say so in: its
   count is kept by the process and added to the first ring a thread claims, by
   whichever of the two comes second. A second isolate on a thread that already
   has a stream is such a thread: one stream is one isolate, so the second has
   none of its own, and it is counted the same way.
7. A process that holds rings and ends with none of them claimed, or that was
   announced and never granted one, is named by the recorder (`processes`,
   "Stored files"). That is the trace of a renderer whose threads had no ring to
   count themselves in.
8. The browser asks the recorder for a renderer's later rings no oftener than
   every 50 ms: asks that come sooner are joined into one request for the
   largest count asked, never dropped. A renderer holds at most 256 rings in
   all. A renderer that asks for more gets none, its threads without a ring
   count themselves as in 6, and the browser says so once in a
   `recording_ring_limit_reached` gap event, as `recording_rings_unavailable`
   says a grant was short or the recorder did not list the renderer.
9. The main isolate of a renderer is not destroyed before the process exits, so
   its stream ends `producer_gone`, as a killed process's does, with every word it
   stored kept. That is a complete stream (condition 1 of "Complete"); only a
   worker's stream, whose isolate is torn down, carries V8's own `stream_end`.
10. Which processes have the V8 flag. `--reb-recording` travels in `--js-flags`, and
   at the pinned Chromium only a renderer receives or reads that switch, so the
   isolates that start a stream are Blink's (the main isolate and every worker
   kind, all through `V8Initializer::InitializeV8Common`). The flag is not given
   to the browser, GPU or utility processes or to a snapshot builder, and the
   isolate of the proxy resolver in a utility process initialises V8 with no
   flag. A renderer the session does not record (a WebUI page, or a context it
   does not own) still has the flag and its isolates still start streams, which
   get no sink: V8 keeps their words in memory up to its bound and then counts
   them as dropped. They are not the target's code and the recording does not
   list them; the browser reports only the WebUI exclusion, in the session's
   evidence timeline.

### What says so when a thread or process could not be recorded

A recording is complete only if no thread that ran page script went unrecorded
without a trace. Each case below leaves one, in the place named, and the verifier
does not call a recording with any of them complete. (A renderer that is killed
is not one of them: its ring keeps every word, the recorder stores the word in
progress as the last word, and the stream ends `producer_gone`.)

| Case | Where it is recorded |
| --- | --- |
| A renderer was announced and never granted a ring (the request was lost, the recorder refused it, or the browser was backing off) | manifest `processes` (0 rings) and an `incomplete` reason; the browser's own counts in `<socket>.browser-status` and a `recording_rings_unavailable` gap event |
| A renderer the recorder was never told of (the announce failed) | `<socket>.browser-status` `announces_failed`, which the verifier reads; the same gap event |
| A renderer with no probe channel, so no host and no rings | announced by `RenderProcessWillLaunch` with no process ID yet (the recorder shows "not known yet") and a `recording_process_without_probe` gap event |
| A worker that starts before the first grant arrives | counted by the process and added to `unserved_threads` of the first ring a thread claims |
| A thread that finds no free ring | `unserved_threads` (offset 200), summed over every ring of the process, an `incomplete` reason |
| A second isolate on a thread that already has a stream | counted the same way; V8 counts the words it could not store |
| A renderer that holds 256 rings and asks for more | `unserved_threads` and a `recording_ring_limit_reached` gap event |
| A renderer that ended holding rings of which no thread claimed one | an `incomplete` reason naming the process, unless the browser said it never got a page: then `"unused": true` in its `processes` entry, and no reason |
| A renderer that ended granted no ring | an `incomplete` reason that stays for good, also after the host is launched again under the same name |
| A ring the recorder retired before a thread claimed it | never claimed (`0xFFFFFFFF`); the thread counts itself as above |
| A ring the page cut short or whose counters are hostile | stream state `lost` and an `incomplete` reason |
| A producer that gave up waiting, or a disk that filled | stream state `gave_up` or `disk_full`, `discarded_words` |

Two things are outside this on purpose. Renderers of a browser context the
session does not own run no code of the target, and neither do the browser's own
WebUI pages: they have no probe, no rings and no announce, and the session's
evidence timeline records that it excluded them. A browser that cannot reach the
recorder at all is not complete: the browser says so in the status file, and the
launcher says NOT COMPLETE from its own counters whatever the recorder's files
hold.

## Stored files

The recorder writes `recording/` in the session folder:

| File | Content |
| --- | --- |
| `streams/<stream>/<n>.rebr` | chunk `n` of a stream, from 0 |
| `manifest.json` | `reb-recording-manifest-v1`, replaced whole |
| `recorder.lock` | empty; a running recorder holds an exclusive `flock` on it, so a second recorder is refused and `capture clear` refuses while it runs; a closed recording keeps the empty file |

The folder and its files, the ring files included, are readable by the user only
(0700 and 0600). They hold page source, module bytes, event copies and, later,
values from the network, so they are sensitive capture like retained request
content: `capture clear` removes them once no recorder holds `recorder.lock`
and refuses, without removing anything, while one does, or when the folder or a
file in it is a link, another user's or readable by others; the answer says how
many files and bytes went. The index a reader builds beside the folder
(`recording-index/`, user-only) and the replays of it (`recording-replays/`,
user-only, [replay tool](../docs/product/replay-tool-v1.md)) hold what the
recording held, so the same clear removes them as soon as the recording has gone,
and a clear that refuses leaves them with the recording. A running replay holds
`recorder.lock` shared, so a clear refuses meanwhile. Evidence packages never
contain any of these. The recorder stops
with `disk_full` before it would leave less free disk than the artifact
receiver's reserve. Over MCP, blobs and input values follow the content
permission; counts, offsets and function numbers do not need it.

While a recording runs, the folder also holds `rings/<stream>.ring`, the ring of
each stream the manifest does not yet list as sealed, which a recorder started
again maps to go on, and `reserve.bin`, 2 MiB kept back so that the manifest can
still be written on a full disk. A ring file is removed once the manifest that
lists its sealed stream is durable, and `reserve.bin` when the recording closes.
A reader needs neither.

Order matters for the ring: the chunk files of a stream are synced, then the
manifest that lists the stream as sealed is written and synced, and only then
the ring is removed. The recorder keeps the header page of a removed ring
mapped to the end, because the count of threads that found no ring
(`unserved_threads`, offset 200) lives in the first ring of a process and is
summed over every ring, sealed or not, when the manifest closes. A mapped file
keeps its blocks after the unlink, and on a full volume they are the blocks the
last manifest needs, so the recorder first cuts the file down to its header
page when no thread writes its words any more (the thread ended, gave up
waiting, or its process is gone). A stream sealed while its thread may still
write keeps its size, since a store into a block that is gone would end the
page. The count is not an event: a page can raise it until the recorder ends.

A volume can refuse the last manifest for room even after the reserve is handed
back, because a file system returns the blocks of a removed file some time later
(APFS: up to several seconds). The recorder tries again until 10 seconds after
the first refusal, a time for the whole stop and not for each attempt. A
manifest that was never written leaves the recording open, which a reader does
not find complete.

A recorder that was started by a process ends, as a stop would end it, when that
process is gone (the launcher was killed): it drains what the producers wrote
and closes the manifest, since nothing else would stop it.

A recorder started again over a folder that holds chunk files does not read a
sealed chunk back when the manifest it replaces lists that chunk with its
digest and its size: the files can hold tens of GB, and a producer gives up
when nothing is drained for 30 seconds. The digest stays the one from when the
chunk was written, never one taken from what the drive holds now, so a chunk
that changed while no recorder ran still fails the verifier and is never
repaired. A listed chunk whose size changed, and a chunk the manifest does not
list (the open chunk and the few sealed after that manifest), are read and
hashed; a size that disagrees with the manifest is named in the manifest's
`incomplete` list and the stream is `lost`.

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
 "processes": [{"owner": 3, "process_id": 501, "rings": 16}],
 "streams": [{"stream": 1, "process_id": 501, "thread_id": 7, "thread_kind": 1,
   "state": "ended", "words": 2100000, "discarded_words": 0,
   "chunks": [{"words": 2097152, "sha256": "..."},
              {"words": 2848, "sha256": "..."}]}]}
```

The listed streams have distinct numbers; a manifest that lists one twice is
refused. `state` is `writing`, `ended` (the producer finished the stream),
`producer_gone` (the process died and every word it stored was kept), `gave_up`
(the producer stopped waiting; the stream is whole up to `words`), `disk_full`
or `lost` (a chunk file of the stream could not be written, closed or found, so
the stream is only what the manifest lists). `sha256` covers a chunk's words.
`closed` becomes true when the recorder has stored every stream of the session
and synced the files to the drive. `incomplete` lists reasons that concern the
whole session. `processes` lists the page processes the browser announced to the
recorder before they could run a script, each with the number of rings it was
granted in all (`rings`); a process with 0 is a reason in `incomplete`, since
its threads have no stream. A manifest without the key lists none.

The browser names a renderer by its host, and a host whose process was lost is
launched again under the same name, so the recorder counts a process from its
announce to its release: a release ends it, and an announce or a grant for the
same name afterwards begins a new one with no rings, so the rings of the first
never stand for the second. A process released with no ring keeps its reason for
good (`ended without ever being granted a ring`), as one the process launched
next under its name could otherwise hide. A process released with rings of which
no thread ever claimed one has a reason too (`no thread of it claimed a ring`):
its main thread takes the first ring of its process as soon as V8 exists, so
rings that were all left unclaimed are rings it could not use, a descriptor it
could not map or a V8 that was not recording, and whatever the process ran has no
stream. The claim is read from the rings before the unclaimed ones are removed.
One exception is not a loss: a spare renderer that ended, or was still starting
when the session ended, before V8 existed in it. The browser says of it that it
never put a page in the process, and the entry gets `"unused": true` instead of a
reason. The key is written only then. A process that claimed a ring never has it,
whatever the browser said, and a process nobody said this of keeps its reason: a
connection that broke before the release arrived leaves the loss named.

The browser process also says how it fared with the recorder in a file of its
own, `<recorder socket>.browser-status` (`reb-recording-browser-status-v1`:
`announces_failed`, `grants_failed`, `grants_short`), written at the moment one
of them first happens and after each. It is a second path to the same question
as `processes`, for the requests the recorder never saw, and a verifier given it
reports a recording complete only when all three are 0. A file that does not
exist says nothing went wrong; one that cannot be read is a reason.

## Complete

A stream is whole when all of this holds, and a reader checks it from the files
alone:

1. The manifest is closed, lists the stream as `ended` or `producer_gone`, says
   the producer discarded no words (`discarded_words` 0), and lists no reason,
   no unlisted stream folder and no thread that found no ring.
   A recording that holds no stream is not complete: nothing was recorded.
2. The chunks are contiguous from word 0, their digests match, and they hold
   exactly `words` words.
3. The first record is `stream_begin` of version 1, its coverage has bits 0 and 1 and no
   `js_uncovered` follows it, and every `checkpoint` and `stream_end` names its
   own index.
4. Every record is whole. In a `producer_gone` stream the last may be cut short,
   by the rule for its last word. An `ended` stream's last record is a whole
   `stream_end`; a stream that says it ended and stops in any other place is not
   whole.
5. The decoder consumes every word and every decision, and finds every function,
   module and blob it needs.

Conditions 1 to 4 say the recording kept everything it was given. Condition 5
says it was given everything.

A reader looks at folders under `streams/` named by digits and at files in them
named by digits and `.rebr`. Any other name, such as the `.DS_Store` a file
browser leaves behind, is not part of the recording and is ignored; a digit
folder or a chunk file the manifest does not list is.

A whole stream still does not tell: the order of racing accesses to shared
memory, how long the page would have taken unrecorded, and what ran between the
last stored word and a kill. Between two decisions that last stretch is at most
one straight piece of code.

## What a step is

The stream holds decisions, never steps, so a step is a count a reader makes
while it runs the stored code against the decisions. The reader of the backend
(`apps/origin-trace-backend/src/recording_stream/`) counts like this, and a
step number it returns means this:

- Every Wasm or JavaScript instruction that runs is one step, the structure
  instructions included. A call is one step, and so is the return that leaves a
  frame.
- Wasm `block`, `loop` and a block's `end` are steps when control reaches them.
  The `end` of the function is a step and leaves the frame.
- An `else` is a step only when control falls into it from the end of the `then`
  arm, and it goes past the `end` of the block, which does not run. A false `if`
  goes to the instruction after its `else`, with no step for the `else`, or,
  with no `else`, to the `end`, which then runs as a step.
- A `br` is one step. It goes to what follows the `end` of a block (that `end`
  does not run), or to the first instruction after the `loop` opcode and takes
  the loop tick.
- A legacy `try` is a step when control reaches it. A `catch` or `catch_all` is
  a step only when control falls into it from the end of the body before it, and
  it goes past the `end`, which does not run. A landing continues after the
  `catch` or `catch_all` of the clause it takes, so that instruction does not
  run. A `delegate` runs as an `end` does when its body finishes without an
  exception; an exception it forwards never reaches it.
- A tail call is one step. Its callee takes the caller's place, and the stand-in
  frame that stays for a tail-called host function counts as no Wasm frame.
- A trap is a step when the instruction ran and failed; a stop is not, because
  the instruction did not run.

A step does not appear in a frame count: a trap or stop record counts Wasm
frames, never steps.
