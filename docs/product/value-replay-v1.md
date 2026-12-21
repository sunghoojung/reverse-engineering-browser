# Reading a guest VM's values from a replay, v1

Status: the mechanism is proved in V8's own tests on small programs. There is no
product replayer. This page says what was shown, what was not, where a replayer
could live, and the order to build it in.

## The idea

A complete recording holds every step and every outside input of a page, and no
values, so it cannot answer "what was on the guest VM's stack at step N". Writing
the values down live would slow the page, and a page that times itself could
notice. Instead the page's code runs a second time, offline, with every outside
answer taken from the recording. That run may be watched as heavily as needed:
its clock is the recording. If it writes the same recording again, word for word,
it took the same path with the same inputs, and what was read from it is what the
live run had.

## What the tests show

V8 patch `0033` adds the cctest file `test-reb-replay-values.cc` and changes no
V8 code. Each test records a guest with the machine's own clock and random seed
and a random answer from the embedder, then replays it from the recording alone,
script text included. The page also logs its state at every dispatch. The
recording does not contain that log, and it is what the replay is compared with.
The numbers are from the x64 job of one CI run; the arm64 simulator job passed too.

| Guest | State read | Result |
| --- | --- | --- |
| Stack machine, `switch (op)` | program counter, opcode, stack pointer, counter, a parameter and the stack array, in interpreter registers | 466 of 466 dispatches equal, 4,693 stream words the same |
| Handler table, `handler(code)` | captured variables, an `Int32Array` of registers and a plain object | 37 of 37 equal, 3,850 words the same |
| Wasm machine, `br_table` | three locals and the top of its stack in linear memory | 92 of 92 equal, 3,601 words the same |

The only words left out of the comparison are the recorder's own timestamps.

**Altered recordings.** With the last recorded answer changed so that a branch
goes the other way, the replay stopped at the first dispatch after that branch and
named the word where it left the recording. That was three dispatches after the
input: the states read in between were wrong, and nothing could tell yet. With an
answer changed so that no branch differs, the replay ran to the end and the
difference was found where the script's result goes back to the embedder. So:

- a replay's values are proved only when the whole stream matched, not while it
  runs, and a reader has to say which of the two it is;
- a changed input that alters no decision and no output is not found by a replay.
  The digests of the stored chunk files are what protect against that.

## How the values are read

A breakpoint is set at the dispatch when the script is compiled, through V8's own
debug interface, which is what DevTools uses. V8 puts it in a copy of the
bytecode, so the source is not edited and the stream does not change. The test
finds the dispatch by its text; a product would take its source position from the
recording. Two readers were compared and agree:

| Per dispatch, x64 | Time |
| --- | --- |
| replay with no reader | 0.24 µs |
| pause, nothing read | 5.6 µs |
| pause, read by the registers and context slots found once at the first pause | 8.1 µs |
| pause, read through the debugger's scope objects | 16.0 µs |

These are single runs of a build with V8's checks on, for six small values written
as text. At 8.1 µs, a million dispatches take about 8 seconds and a hundred
million about 14 minutes. Most of the cost is the pause. A replay-only observer
inside the interpreter would avoid it, at the price of new V8 code; it is worth
building only when a real recording is too slow. Stopping at a chosen range of
steps needs no new V8 code.

The reader uses V8's internal accessors and reads own data properties only. The
public V8 API is not an option: reading an object through it is itself a crossing
that the stream records, and it could run a getter of the page.

**What it cannot read:**

- *Values that no name holds.* In `switch (code[pc++])` the opcode is a temporary
  when the pause comes; `code` and `pc` are readable and give it. A variable V8
  gave no place, because nothing uses it, does not exist to be read.
- *Variables of functions that have returned and that no closure captured.* Those
  a closure captured are readable from code that can reach them, as in the second
  guest. State held only by another closure needs a walk from that function.
- *Places between statements.* JavaScript can pause at statements, calls and
  returns, not at every bytecode. Wasm can pause at every instruction.
- *Values an optimizing compiler removed*: this does not arise, because a replay,
  like the recording, runs only the interpreter and Liftoff.

**Wasm** needs three things JavaScript does not: the module must be compiled for
debugging, locals come by number because names are rarely there, and the reader
must know where in linear memory the guest keeps its stack. The recording's own
Liftoff instructions stayed in the debugging code. Globals, tables, the operand
stack and more than one memory were not tested.

## What was not shown

- **No browser was involved.** The embedder was one function. The replayer in the
  tests knows ordinary objects, arrays, buffers, promises, functions and one write
  kind. It stops the process at an entity, write or read it does not know.
- **A page's globals are not in the stream.** The recording holds each call of
  `document.cookie`, but not that `document` exists, which properties `window`
  has, or their prototypes, until one crosses. `typeof`, `in` and
  `Object.keys(window)` cross nothing for ordinary properties. The tests gave the
  replay the same global by hand. This is the main open problem.
- **Size.** The longest replay was 17,255 dispatches.
- **Another processor or build.** Both runs used the same V8 binary. A replay must
  use the V8 revision, patches and flags of the recording, and ICU and Temporal,
  which the CI's V8 is built without. Whether a macOS arm64 recording replays on
  Linux x64 is untested.

## What stays impossible

- **Threads sharing memory.** The order of racing reads and writes is not
  recorded. A stream says where such memory became visible to a second thread;
  nothing after that point can be claimed.
- **Anything the stream marks as not kept**, a stream with a gap, or one whose
  coverage lacks JavaScript, Wasm or outside inputs. A replayer has to refuse
  these, or stop at the mark and say so.
- **Pages that watch the garbage collector** with `WeakRef` or
  `FinalizationRegistry`: the stream does not claim to reproduce collection.
- **What the browser did inside.** Layout, painting and the network are answers in
  the recording, not things a replay can look into.

Workers are separate streams and would be replayed one at a time, subject to the
first point.

## Where a replayer can live

Times and sizes marked *estimate* have not been measured.

| | Standalone program | Mode of the browser |
| --- | --- | --- |
| What it is | The patched V8 with the replayer, no Blink | Brave with a switch that answers Blink's bindings from a recording |
| The page's globals | Must be supplied, see step 2 | Real, made by Blink |
| New code | The replayer, a stream reader, a control protocol | The same, plus stopping Blink from running scripts, timers, events and network by itself |
| Build for macOS arm64 | V8 only. The Linux CI job takes 3 to 6 minutes warm and one to two hours cold. A hosted macOS runner is an *estimate* of the same order and may be short of memory | Hours, on the maintainer's machine: hosted runners lack the disk |
| Test in CI | Every pull request, as the V8 tests are now | Not in CI |
| Ship | One signed program beside `reb-api`, *estimate* tens of MB; it needs the permission to generate code if the hardened runtime is on | No new file, but only with a new browser release |
| Risk | The globals differ from the page's and the replay leaves the recording early, visibly | A Blink path that is not cut off touches the network or the user's profile |

Both execute captured page code. [SAFETY](../../SAFETY.md) today allows exactly one
offline path that does, the Wasm runner, which has no code generator. A replayer
runs captured code in a real engine, so it needs a policy change first, an explicit
confirmed request, and a process with no network and no access to files.

**Recommendation: the standalone program.** It can be tested in CI, it cannot reach
a site, and it does not wait for browser releases. The browser mode is the fallback
if supplying the globals turns out not to work.

## Order of work

1. **Measure the gap.** Take one complete recording of an owned page with the next
   Brave build and list, without running it, every entity, write, read and callback
   the replayer cannot play. This decides how large the rest is.
2. **Test the globals.** The names, prototypes and accessors of a page's global
   come from Blink's templates, which should be the same for every page of one
   browser build and exposure (secure context, worker or page). Test whether one
   dump for each build, shipped with the replayer, is enough. If it is not, a
   recording has to carry them, which changes what is recorded live.
3. **Decide the policy** for running captured code in an engine.
4. **Move the replayer** out of the test file into a program built by CI, with ICU
   and Temporal on, that refuses what it cannot replay and reports *followed to
   the end*, *left at word W, step N* or *cannot play record R*. No values yet.
5. **Add reading**: a dispatch place and names or locals, over a range of steps,
   each answer carrying whether the whole stream matched.
6. **Then** the reader's API and UI, and a faster observer if real recordings
   need one.

Step 1 needs the maintainer's browser build. Step 2 can start without it.
