# Reading a guest VM's values from a replay, v1

Status: the mechanism is proved in V8's own tests on small programs, and
[the replay tool](replay-tool-v1.md) is the program built on it. It has replayed
recordings of [owned pages](replay-tool-v1.md#pages-of-real-sites) that a real
browser made; no page of a real site was opened. This page says what was shown, what was not, where a
replayer could live, and the order to build it in.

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
  runs, and a reader has to say which of the two it is: the first line of
  [`values.jsonl`](replay-tool-v1.md#the-lines) has the verdict, and each state whether
  all before it agreed;
- a changed input that alters no decision and no output is not found by a replay.
  The digests of the stored chunk files are what protect against that.

## How the values are read

A breakpoint is set at the dispatch when the script is compiled, through V8's own
debug interface, which is what DevTools uses. V8 puts it in a copy of the
bytecode, so the source is not edited and the stream does not change. The rest of V8
must not learn of it: with a debugger that it knows, `await` and promises run another
way, and the stream does change.

The first tests had two readers, for names alone. Patch `0048` added one that
[follows a dispatcher](replay-tool-v1.md#following-a-dispatcher) without names, and since
`0052` it is the only one: a recipe with names gets the same reading, from those
variables on.

| Per dispatch | Processor time |
| --- | --- |
| replay with no reader | 0.3 µs |
| pause, nothing read | 1.6 µs |
| pause, and six small values read and written to `states.bin` | 1.9 µs |
| the line of `values.jsonl`, made by the launcher afterwards | 17 µs |

These are of one stack machine of 17,250 dispatches on an Apple M-series Mac, the middle
of five runs. So a million dispatches take two seconds more in the replay, and 17 for
their lines. Most of the cost in the replay is the pause. A replay-only observer
inside the interpreter would avoid it, at the price of new V8 code; it is worth
building only when a real recording is too slow. Stopping at a chosen range of
steps needs no new V8 code.

The reader uses V8's internal accessors and reads own data properties only. The
public V8 API is not an option: reading an object through it is itself a crossing
that the stream records, and it could run a getter of the page.

**What it cannot read:**

- *Values that no name holds.* In `switch (code[pc++])` the opcode is a temporary
  when the pause comes; `code` and `pc` are readable and give it. A variable V8
  gave no place, because nothing uses it, does not exist to be read, and says so.
- *Variables of functions that have returned and that no closure captured.* Those
  a closure captured are readable from code that can reach them, as in the second
  guest. State held only by another closure needs a walk from that function, which
  [following a dispatcher](replay-tool-v1.md#following-a-dispatcher) does.
- *Places between statements.* JavaScript can pause at statements, calls and
  returns, not at every bytecode. Wasm can pause at every instruction.
- *Values an optimizing compiler removed*: this does not arise, because a replay
  runs only the interpreter and Liftoff.

**Wasm** needs three things JavaScript does not: the module must be compiled for
debugging, locals come by number because names are rarely there, and the reader
must know where in linear memory the guest keeps its stack. The recording's own
Liftoff instructions stayed in the debugging code. Globals are read whatever their type
is. Tables, the operand stack and more than one memory were not tested.

## What was not shown

- **No browser was involved in these tests.** The embedder was one function. What the replayer
  cannot play today is a list in
  [the replay tool](replay-tool-v1.md#what-it-refuses); it stops there and says so.
- **A page's globals are not in the stream.** The recording holds each call of
  `document.cookie`, but not that `document` exists, which properties `window`
  has, or their prototypes, until one crosses. `typeof`, `in` and
  `Object.keys(window)` cross nothing for ordinary properties. The tests above gave
  the replay the same global by hand. [The page's global](#the-pages-global) has the
  answer found since.
- **Size.** The longest replay was 17,255 dispatches.
- **Another processor or build.** Both runs used the same V8 binary. A replay must
  use the V8 revision, patches and flags of the recording, and ICU and Temporal,
  which the CI's V8 is built without. Whether a macOS arm64 recording replays on
  Linux x64 is untested.

## The page's global

Step 2 below asked whether one description of the global for each browser build is
enough. It is, with a few rules beside it, as far as these two tests reach.

**Every fresh page has the same global.** `tools/global-shape/walk.js` runs before
any other script and describes the global and everything reached from it: keys in
order, attributes, kinds, prototypes, class names, and each function's name, length
and whether it is native. It holds digests of values, not values. In the paired
v0.6.0 Brave on macOS arm64, on pages served on loopback, all 15 dumps of a fresh
window were the same 1,849,653 bytes: a bare page and one
with forms, frames and scripts; a top page, a same-origin frame and an
`about:blank` frame; seven new profiles; Brave alone, a session with the least
capture and one with the default. The four dedicated worker dumps were equal too.

| Exposure | Objects | Dump | gzip |
| --- | --- | --- | --- |
| Window, secure context | 11,622 | 1.85 MB | 292 KB |
| Window, not a secure context | 9,868 | 1.58 MB | 249 KB |
| Window, cross-origin isolated | 11,631 | 1.85 MB | 293 KB |
| Dedicated worker, secure context | 3,816 | 0.64 MB | 105 KB |

**All the differences found, and their causes:**

| Difference | Cause | What a replay needs |
| --- | --- | --- |
| 1,754 objects are missing, `cookieStore`, `caches` and `GPU` among them | not a secure context | one dump for each exposure |
| `SharedArrayBuffer` and `measureUserAgentSpecificMemory` are added | cross-origin isolated | the same |
| another global altogether | worker | the same |
| `0`, `1` on the window | the page has frames | not in a fresh page. The browser made them, see below |
| `alsoNamed`, `namedImage`, `picture`, `namedFrame` on `document` | elements with a name | the same |
| page variables and functions | page code | nothing: the replay runs that code |
| a frame's `Temporal` is the object of the window that read it first | V8 makes `Temporal` at its first use, in the context that asks | nothing, if the replay's V8 does it too |

### What of a dump is the machine's

A dump of a release is made on one Mac and used on others, so what in it could be that
Mac's was looked for (2026-12-23, the browser of v0.6.2 before its release, Apple M5 Pro).
The dumps of the window and of every kind of worker came out byte for byte the same from
two builds of the browser, from new profiles, and with German in place of English. What a
dump holds of values are the constants of the interfaces and digests; none is a size of
the screen, a language, a name of the machine or anything Brave randomises.

**The WebGL extensions are the graphics processor's.** `--constants` adds their objects at
the end of the dump, 75 on that Mac. Without a graphics processor there are none, and
with Chromium's software renderer 66, one of them another. Everything before them is the
same bytes. An audio worklet has no WebGL, so its dump has nothing of the machine.
ANGLE decides which extensions a Mac has by the family of its Apple processor and asks for
family 7 at most, which is the M1's, so every Mac with Apple silicon has the same. That
was read in its sources and tried on one Mac.

A browser in a virtual machine, or one started without its graphics processor, has fewer.
The other way round, a replay with a dump that lacks an extension the page used is refused
where the page got it, with its name (`EXTColorBufferFloat`), and one with more extensions
than the browser had matches. Neither gives a wrong value. So the packer of a release
refuses dumps that were made without an Apple graphics processor.

A session does not make its own dump. The walk has to run in a page of its own before any
script, and in each kind of worker. `tools/global-shape/collect.mjs` does that from a
source checkout in under a minute, and `--replay-global` and `--replay-worker-global`
name what it left.

No difference came from Brave's randomisation: it changes values, not shape. The walk
does not look at what only a call returns, such as the prototype of
`new Headers().entries()`.

**A replay on a global made from a dump follows the recording.** V8 patch `0036` (tests
only) has a small embedder with five interfaces, constants, accessors, methods, an
object that answers for element names, and interface objects made at first use. A page
walks all of it with `typeof`, `in`, `Object.keys`, `Reflect.ownKeys`, descriptors and
`toString`, and puts every character through a branch. The replay's global was made
from the walker's dump and none of the embedder's code. It wrote the same 7,407 words
on x64 and in the arm64 simulator. With one attribute of the dump changed, or two
properties swapped, it left the recording.

**What the dump cannot say.** The test supplies the first two as rules. They are facts
about the browser's classes, the same on every page, so they belong in a table beside
the dump, made from Blink's sources:

| Feature | Why the dump misses it | What it needs | Tested |
| --- | --- | --- | --- |
| Interface objects (`window.Node`) | Blink makes each at its first use, which is a recorded call. It looks like a plain property | the rule that they are lazy | yes |
| Element names on the window | an interceptor on `WindowProperties`. Each lookup that finds nothing else is a recorded call | which classes have interceptors, and which kinds | the getter only. Blink's also has setter, deleter, definer and descriptor |
| Constants (`Node.ELEMENT_NODE`) | the dump has a digest | the walker's `constants` option, which keeps the values of read-only, permanent properties | yes |
| Objects with embedder fields | not visible to a page | the stream has the flag | yes, by rule |
| Two functions sharing one native address | the stream numbers callbacks by address, and a linker may merge equal ones | take the grouping from the recording, or compare streams with callbacks renumbered | no |
| `document.all` | `typeof` says `undefined` and it can be called | a template marked undetectable and callable | no |
| Cross-origin windows and `location` | access checks. The walk cannot read them | the access check handlers, answered from the stream | no |
| Prototypes that cannot be changed (`window`) | only trying shows it | the list of such classes | no |
| Frames and names added by the browser as the page loads | no crossing says when a frame's `0` or a name on `document` appeared | see below | no |

**Is one dump for each build and exposure enough?** For the fresh global, yes. The live
recording needs to carry which dump applies: the browser build, the kind of global,
whether it is secure and cross-origin isolated, and which optional browser features
were on (command-line features, field trials and origin trials can add interfaces, and
were not varied here). It must also say which frames the window had and when, and the
names that became own properties of `document`, because `window[0]` and
`Object.keys(document)` may cross nothing. Whether the present records already say
part of that is for step 1 to find in a real recording.

That test's global is small: 722 objects, most of which come with V8. How far the
11,622 objects of the real dump can be rebuilt without Blink is in
[what a rebuilt global cannot do](replay-tool-v1.md#what-a-rebuilt-global-cannot-do).
macOS arm64 is the only platform dumped.

To run it again: `node tools/global-shape/collect.mjs --browser PATH --out DIR`, then
`node tools/global-shape/compare.mjs A.json B.json`. `make check` runs the walker and
the comparison without a browser, and checks that patch `0036` has the same walker.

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
| The page's globals | Made from [one dump for each build and exposure](#the-pages-global), plus a table of rules | Real, made by Blink |
| New code | The replayer, a stream reader, a control protocol | The same, plus stopping Blink from running scripts, timers, events and network by itself |
| Build for macOS arm64 | V8 only. The Linux CI job takes 3 to 6 minutes warm and one to two hours cold. A hosted macOS runner is an *estimate* of the same order and may be short of memory | Hours, on the maintainer's machine: hosted runners lack the disk |
| Test in CI | Every pull request, as the V8 tests are now | Not in CI |
| Ship | One signed program beside `reb-api`, *estimate* tens of MB; it needs the permission to generate code if the hardened runtime is on | No new file, but only with a new browser release |
| Risk | The globals differ from the page's and the replay leaves the recording early, visibly | A Blink path that is not cut off touches the network or the user's profile |

Both execute captured page code. [SAFETY](../../SAFETY.md) allows it for the
standalone program, with an explicit confirmed request and a process that has no
network and writes only its own folder. It does not allow the browser mode.

**The standalone program was built.** It can be tested in CI, it cannot reach
a site, and it does not wait for browser releases. The browser mode is the fallback
if supplying the globals turns out not to work.

## Order of work

1. **Measure the gap.** Done with v0.6.1 on owned pages:
   [what is still refused or left](replay-tool-v1.md#what-is-still-refused-or-left).
2. **Test the globals.** Done: one dump for each build and exposure gives the fresh
   global, with a table of rules for what a page cannot see. The recording has to say
   which dump applies, and what frames and element names the browser added later.
   See [the page's global](#the-pages-global).
3. **Decide the policy** for running captured code in an engine. Done.
4. **Move the replayer** out of the test file into a program. Done:
   [the replay tool](replay-tool-v1.md). CI builds it without ICU and Temporal; the
   browser build has both.
5. **Add reading**: a dispatch place and names or locals, each answer carrying
   whether the whole stream matched. Done, for every dispatch and not yet for a
   range of steps.
6. **Then** the reader's API and UI, and a faster observer if real recordings
   need one.
