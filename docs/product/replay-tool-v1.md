# The replay tool, v1

`reb-replay` runs the page code of a complete recording again, offline, and
writes what the live run could not afford to write: the values of a guest VM at
each dispatch. It is a small program built from the same patched V8 as the
browser. It answers every outside input from the recording, has no network code,
and says for every run whether it was the same run.

The idea, and what it can never do, are in
[Reading values from a replay](value-replay-v1.md). This page is the design of
the program.

## Where it lives

V8 patch `0039` adds the directory `src/reb-replay/` and two GN targets in V8's
root `BUILD.gn`:

- `v8:reb_replay`, the library: stream decoder, replayer, global builder, value
  reader;
- `v8:reb-replay`, the program. Both exist only in a build that is no component
  build, because they use V8's inner functions; the distribution's output is one
  (`autoninja -C out/Static_arm64 v8:reb-replay`).

The cctests of patches `0031`, `0033` and `0036` had this code inside them. They
now use the library, so the tests and the program run the same code. (The cctest
of patch `0035` keeps a small replayer of its own: its light recordings hold no
scripts, so the library cannot play them yet.) The
standalone V8 jobs build the program and run it on every recording the cctests
write.

A replay needs the V8 revision, patches and flags that recorded, so the program
is built by the browser build, from the same checkout and arguments. It is not a
second product with its own V8.

## Command line

```text
reb-replay --recording DIR --out DIR [--stream N] [--global FILE]
           [--values FILE] [--block-coverage yes] [--v8-flags FLAGS]
           --isolated-by-launcher yes
reb-replay --describe-global FILE --walker tools/global-shape/walk.js --out DIR
```

| Input | What it is |
| --- | --- |
| `--recording` | A session's `recording/`: `manifest.json` and the chunks. One stream is one thread; `--stream` names it when there are several |
| `--global` | A dump made by `tools/global-shape` for the browser build and kind of global that recorded. Without it the page has V8's own global alone. The stream names no function of the browser, so only a page that was handed all of them by a call can do without |
| `--values` | A recipe: which places to pause at and what to read there |

`--v8-flags` passes flags the browser ran V8 with; `--block-coverage` is for the
recordings of V8's own tests. `--describe-global` replays nothing: it rebuilds a
global, walks it with the same walker and writes `rebuilt.json`, which
`tools/global-shape/compare.mjs` compares with the browser's.

The program takes nothing away from itself, so it replays only when it is told
it was isolated. `tools/replay-recording.py` isolates it and passes the option;
do not start a replay by hand. A `values.jsonl` past 1 GiB is cut there, and
`replay.json` says `file_is_truncated`.

There is no other input. Script and Wasm module text come from the stream's own
blobs, by digest.

| Output | What it is |
| --- | --- |
| `recording/` | The replay's own complete recording, in the format of the original, so the existing reader indexes it |
| `values.jsonl` | One line for each pause: the word of the stream it stands at, the site, the values |
| `replay.json` | The verdict and what it rests on |

## What "matched" means

The replay records itself. Its stream is compared with the recording while it
runs, word by word, and the run **matched** only when every word was compared and
both ended together. Three kinds of words are left out of the comparison, and
counted in `replay.json`:

- the recorder's own clock (`stream_begin`, `time`, `task_begin`, `checkpoint`);
- the two machine addresses of a stack overflow record;
- the flag hash in `stream_begin`, which is reported when it differs.

| Verdict | Exit code | Meaning |
| --- | --- | --- |
| `matched` | 0 | The same run. The values are the live run's |
| `left` | 3 | A word differs. The verdict names the first one, the record it is in and the page code that was running. Values read before that word are kept and marked unproved |
| `refused` | 4 | The replay cannot go on, or cannot start, and says at which word and why |
| `matched_incomplete` | 5 | Every word the recording holds matched, and the stream is not whole: [see below](#when-a-match-is-whole). `recording_lacks` says why |
| usage error | 2 | A bad argument, an unreadable file, no `manifest.json`, or a recording whose chunks do not fit it |

### When a match is whole

`matched` is for a stream that is whole as `reb-recording-verify` means it,
steps 1 to 4 of ["Complete"](../../protocol/native-recording-stream-v1.md#complete):

1. The manifest is closed, lists the stream as `ended` or `producer_gone` with no
   discarded word, gives no reason and leaves no stream folder out. What the
   browser said of the recorder is not in the recording's folder:
   `replay-recording.py` takes it from the session's
   `recording-verification.json`, and a session without one is not called whole,
   nor is one whose report names another session or other word counts than the
   recording holds.
2. The chunks are the ones the manifest lists. Otherwise nothing is replayed.
3. and 4. No record is cut, an `ended` stream ends in its `stream_end`, and every
   `stream_end` and `checkpoint` names its own index.

In one case the replay asks for more than the verifier: step 4 lets a
`producer_gone` stream cut its last record, and a replay of such a stream is
`matched_incomplete`.

`ended_by`, also in `run.json` and in the printed line, is `stream_end` when V8
closed the stream and `process_exit` when it stops where its process did, as a
renderer's main stream does. Neither says that the page had finished: a match
covers what the page did until the recording stopped. It is `neither` for a
stream the recorder or the producer gave up.

A changed input that alters no decision and nothing the page hands out cannot be
seen by any replay. The digests of the chunk files are what protect against that,
and the program checks them first.

A recording is written by the process that ran the page, so every word of it may
be hostile. The program is built only with a hardened libc++, which checks each
index, and it checks each range, cast and blob number it takes from a record.
`buffers_with_unrecorded_writes` counts the buffers the recorder could not
watch: a value read from one can differ under `matched`.

The browser writes records of its own into a stream, and each ends the branch
word before it. A replay has none of them, so the two streams cut their words
differently from there to the next record. Those stretches are compared decision
by decision instead of word by word.

The locale and the time zone are the recording's, never the host's. A stream
with no configuration record read no outside input and runs with UTC. A page
whose locale, time zone or ICU changed while it was recorded is refused.

## What it refuses

Before running:

- a recording whose chunks are missing or are not what the manifest's digests say.
  A stream that was cut short is played to its last word, and ends as
  `matched_incomplete`;
- a coverage word without JavaScript, Wasm or outside inputs;
- another V8 version;
- a script whose text the stream does not hold;
- a global dump that is malformed or was cut short.

While running, at the word that needs it:

- a value the stream marks as not kept, when the page is about to receive it;
- an object type that this program's V8 numbers differently from the browser's.
  The build arguments of the two decide the numbers, so build the program in the
  source tree of the browser that recorded;
- a stack overflow that the recorded page met while entering a function, when the
  replay runs out at one of V8's earlier checks instead. Which check a recorded
  page reached depends on how its process was laid out, so one program's
  recordings can replay and another's be refused;
- memory shared with another thread, and dropped crossings;
- a second global in one thread, such as a frame of the same site;
- a Wasm module the browser compiled or started itself;
- a record this version has no player for, by its name;
- **a value or an object of the global that neither the dump nor the recording
  has**: the refusal names the path, such as `Node.DOCUMENT_NODE`, and the page
  code that read it.

It never guesses. A default value would send the page another way, and the
difference would show up somewhere unrelated.

## The global

One dump for each browser build and kind of global gives the shape. What a dump
cannot say is taken from the recording where the recording shows it: a class
whose objects answered through an interceptor has one, and a plain property that
was answered by a call is made at first use. The rest is in
[What a rebuilt global cannot do](#what-a-rebuilt-global-cannot-do).

## What a rebuilt global cannot do

The dump of the paired v0.6.0 Brave (`tools/global-shape/dumps/`) has 11,622
objects. CI rebuilds it in the bare V8 on every run, walks the result with the same
walker and compares the two:

| | Objects |
| --- | --- |
| reached from the global, and the same in both | 11,573 |
| of those, V8 already had | 691 |
| functions made from templates, which bring their prototypes | 9,969 |
| only in the browser: `document`, `navigator` and 20 more roots, with what hangs from them | 49 |

The keys, their order and attributes, the prototypes, class names, function names
and lengths are equal, but for six strings in `chrome.app` that the dump holds only
as digests. The 49 are made when the recording shows the browser handing one out.
On this global the 20 recordings of guest VMs and dispatchers replay word for word.
Those programs use little of it. **No page that uses the real interfaces has been
replayed on it**; that needs a real recording.

Equal to a walker is not equal to a browser. These are the gaps known, and what
happens at each:

| What | At a replay |
| --- | --- |
| A value the dump holds as a digest | refused, with the path: `the page reads Node.DOCUMENT_NODE, whose value ...` |
| An object that is made by the browser and that the recording never hands out | refused, with the path |
| `document.all`: `typeof` says `undefined` of it | refused where the page gets it |
| An object of a class the global has no interface for, or with access checks, such as a cross-origin window | refused, with the class |
| A function that the browser compiled itself, such as an `onclick` attribute | refused, with its script |
| A second global, such as a same-site frame | refused |
| A function whose source is not native, in a dump taken after page code ran | made, and listed under `problems` |
| A class that answers for names or numbers (an interceptor) | made only when the recording shows one answering. If none ever answered, a lookup finds nothing, and in the browser it would have been a recorded call: the replay leaves the recording there |
| A plain property that the browser makes at first use | the same: from the recording |
| Two functions of one name (`get type` is in 60 interfaces) | when the browser hands one out as a value, the stream has only its name. A new function is made, which is none of the interface's own: a page that compares it leaves the recording |
| A method of the window called on something that is no window | the browser throws. The replay does not, and leaves the recording |
| Prototypes that cannot be changed (`window`) | a page that tries succeeds, and leaves the recording if it looks |
| `0`, `1` for frames, and element names on `window` and `document` | no record says when they appeared. The replay leaves the recording if the page looks |
| `Intl` and `Temporal` | the browser build has them. CI's V8 does not, so there they are functions without an answer |

So the refusal is by name where the page meets a missing value or object. Where only
behaviour is missing, the replay cannot know, and the comparison finds it at the next
decision that differs. It is reported as `left`, with the page code that was running.

## Values

The recipe is the Wasm guest adapter
([v2](../../protocol/native-wasm-guest-adapter-v2.schema.json)) and the JavaScript
dispatch site file ([v1](../../protocol/native-js-dispatch-sites-v1.schema.json)),
wrapped in one object that adds the one thing neither can say: which names,
locals and memory to read besides the bookmark and the opcode.

```json
{"schema": "reb-replay-values-v1",
 "javascript": [{"site": {"source_sha256": "...", "anchor_offset": 812},
                 "names": ["pc", "sp", "stack"]}],
 "wasm": [{"module_sha256": "...", "site": {"dispatch_module_offset": 129, "...": "..."},
           "locals": [3, 2],
           "memory": [{"memory_index": 0, "base": {"kind": "local", "local_index": 2},
                       "adjustment": 1020, "length": 4, "width": 4}]}]}
```

A pause is V8's own breakpoint, set when the script or module is compiled. It
sits in a copy of the bytecode, so the stream does not change.

## Beside the session

`tools/replay-recording.py` runs the program on a session's recording and stores
the result under `<session>/recording-replays/<n>/`, never under `recording/` or
in the event store. Every folder has a `replay.json` that says it was produced by
a replay and from which recording. A command-line tool is enough for now: no real
recording has been replayed yet, so an API operation would fix a contract before
anyone knows which question it should answer.

## A light recording

An inputs-only recording (stream version 2 or 3,
[the light stream](../../protocol/native-recording-stream-v1.md#the-light-stream))
is one more kind of input, not a second program. **`reb-replay` does not play one
yet: it refuses it at the first word and says why.** Its stream already holds what
a player needs: the text and number of every script, and the place in the page's
code of each call, which is how a replay can tell that it took another path. What
is left to build in the program is to feed those inputs, to map its own script
numbers to the stream's by text, name and origin, to compare the places
(`v8::NativeInputSource::ChecksCallPlaces`) in place of the steps, and to throw a
stack overflow at the recorded depth.

A page that compiles Wasm behind a promise needs one more thing, and version 3
has what it takes
([WebAssembly in a light stream](../../protocol/native-recording-stream-v1.md#webassembly-in-a-light-stream)).
The player numbers the page's calls of the four asynchronous functions, holds what
its own V8 makes for each, and lets a call go on only when the `host_read` of kind
12 with its number stands next. The settle after it then takes the module or
instance of that call. The bytes of a streaming compilation are fed from the
`WasmStreaming` records with the same number, and a module of call 0 is compiled
from its `wasm_module` record, with the URL and imports its entity gives. The
SHA-256 of every module it makes must be that of the record. A version 2 stream
cannot say any of this, so a page of that kind cannot be played from one.

### A worker's light stream

A worker's stream follows the same rules as a page's. The one real one, of a
dedicated worker (2,518 words) beside its page, reads `inputs_complete` in the
recording reader, with conditions 1 to 5 passing and nothing marked, and
`reb-recording-verify` counts the same. It has not been replayed. Replaying it
needs these, none of which exists:

1. The light player above, in V8 (`src/reb-replay`): the program refuses every
   light stream. This is the only part that is known to need V8 changes.
2. A dump of a worker's global for `--global`. `tools/global-shape/collect.mjs`
   dumps a window, which has `document` and lacks `importScripts`. Its `full`
   page does walk a worker's scope, to check the walk, and no replay has been
   given that dump.
3. A first try. No worker stream has been replayed in either version, so
   what the program lacks for a thread that is not a page's main one, such as
   the scripts `importScripts` runs, is not known.

`--stream N` already picks the stream.
