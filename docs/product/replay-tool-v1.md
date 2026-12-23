# The replay tool, v1

`reb-replay` runs the page code of a recording again, offline, and writes what the
live run could not afford to write: the values of a guest VM at each dispatch, and
for a [light recording](#a-light-recording) every step as well. It is a small program built from the same patched V8 as the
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
of patch `0035` keeps a small replayer of its own.) V8 patch `0045` adds the part
that plays a light recording, and `0046` and `0053` what
[pages of real sites](#pages-of-real-sites) do. The standalone V8 jobs build the program and run it
on every recording the cctests write.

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
| `states.bin` | For the sites a recipe [follows](#following-a-dispatcher): everything the dispatcher reaches, at each pause |
| `replay.json` | The verdict and what it rests on |

## What "matched" means

This is about a complete recording. A light one holds less, so its replay
[compares less](#what-is-compared).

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

A process can end in the middle of page code. The replay goes on to the last word
and the run is `matched`, or `matched_incomplete` with one more line in
`recording_lacks` when the recording does not hold all of what the page had done:

- A light recording says where the page was only when it calls out. When its code was
  still running at the end, the line begins `the steps after the last input, at word`
  and names that word and the place of the last call. How far the page got after it
  is in no recording.
- The recording can stop between a record and what tells what it belongs to. The line
  then begins `what the words from`, with the number of the first such word.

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
- a coverage word without JavaScript, Wasm or outside inputs, or in a light stream
  any other than 4 (outside inputs alone);
- a stream of a version this program does not know (it plays 1, 2 and 3);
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
- memory shared with another thread, and dropped crossings. The bytes of a
  streaming WebAssembly compilation that came on another thread are such a
  crossing;
- a run that the browser itself ended in the middle of page code, in a light
  recording: nothing says at which instruction;
- a Wasm module the browser compiled or started itself;
- a function the browser compiled itself, unless it is the handler in an attribute
  such as `onclick`;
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
walker and compares the two (the numbers are for the V8 part of the build before
`0046`, which changes none of them):

| | Objects |
| --- | --- |
| reached from the global, and the same in both | 11,573 |
| of those, V8 already had | 691 |
| functions made from templates, which bring their prototypes | 9,969 |
| only in the browser: `document`, `navigator` and 20 more roots, with what hangs from them | 49 |

The keys, their order and attributes, the prototypes, class names, function names
and lengths are equal, but for six strings in `chrome.app` that the dump holds only
as digests. The 49 are made when the recording shows the browser handing one out.
On this global the 20 recordings of guest VMs and dispatchers replay word for word,
and so do [real pages](#pages-of-real-sites) that use many more of its interfaces.

Equal to a walker is not equal to a browser. These are the gaps known, and what
happens at each:

| What | At a replay |
| --- | --- |
| A value the dump holds as a digest | refused, with the path: `the page reads Node.DOCUMENT_NODE, whose value ...` |
| An object that is made by the browser and that the recording never hands out | refused, with the path |
| An object of a class the global has no interface for | made when the dump holds one, else refused, with the class. `collect.mjs --constants` puts into the dump `performance.memory`, `navigator.webkitTemporaryStorage` and the WebGL extensions the machine has. An iterator of a browser object, such as that of a `FormData`, is made from the WebIDL standard |
| An object with access checks, such as a cross-origin window | made with nothing in it. The page gets what the recording shows the browser answering |
| A function that the browser compiled itself | the handler in an attribute, such as `onclick`, is compiled again from its text. Another is refused, with its script |
| Another window in the same thread, such as a same-site frame | made from the same dump |
| The global of a worker | each kind has interfaces of its own and needs a dump of its own. `collect.mjs --page full --constants` leaves `worker.json`, `shared-worker.json`, `service-worker.json` and `audio-worklet.json`. Without one a worker that uses them leaves the recording. No dump can be made of a paint, layout or animation worklet |
| A function whose source is not native, in a dump taken after page code ran | made, and listed under `problems` |
| A class that answers for names or numbers (an interceptor) | made only when the recording shows one answering. If none ever answered, a lookup finds nothing, and in the browser it would have been a recorded call: the replay leaves the recording there |
| A plain property that the browser makes at first use | the same: from the recording |
| Two functions of one name (`get type` is in 60 interfaces) | when the browser hands one out as a value, the stream has only its name. A new function is made, which is none of the interface's own: a page that compares it leaves the recording |
| A method of the window called on something that is no window | the browser throws. The replay does not, and leaves the recording |
| Prototypes that cannot be changed (`window`) | a page that tries succeeds, and leaves the recording if it looks |
| `0`, `1` for frames, and element names on `window` and `document` | reading one, listing them and asking for a descriptor are recorded calls, and are answered |
| `Intl` and `Temporal` | the browser build has them. CI's V8 does not, so there they are functions without an answer |

So the refusal is by name where the page meets a missing value or object. Where only
behaviour is missing, the replay cannot know, and the comparison finds it at the next
decision that differs. It is reported as `left`, with the page code that was running.

## Pages of real sites

The seven owned pages each do one thing. `tools/first-real-recording.py --site-shapes`
has 28 more, each with something that pages of real sites do. They were recorded with
the v0.6.1 browser, complete and light, and replayed with the `reb-replay` that came
with it and with one made of the same V8 and the sources of patch `0046`. Then a browser
with patches `0043` to `0046` and `0050` recorded the 28 and the seven, and its
`reb-replay` matched all 35, complete and light. No page of a real site was opened.

| What the page does | v0.6.1 | With `0046` | How common |
| --- | --- | --- | --- |
| Timers, animation frames, idle callbacks, a `MessageChannel` | left | matched | nearly every page |
| Mutation, resize, intersection and performance observers | refused | matched | nearly every page |
| Handlers in attributes: `onclick`, `onload`, `onerror`, a form's | refused | matched | very common |
| Dispatched events, a `CustomEvent`, `structuredClone` of maps and sets | refused | matched | very common |
| Several frames of the same site | left | matched | very common |
| An empty frame that lends its unchanged functions | left | matched | common in fingerprinting |
| A frame of another site, and what a page may ask its window | left | matched | common: advertising, sign-in, payment |
| The names on `window` listed, with those of elements and frames | left | matched | common in fingerprinting |
| WebGL extensions, `performance.memory`, the storage quota | refused | matched, with a dump that holds them | common in fingerprinting |
| A worker that reads its own `navigator`, `crypto` and `OffscreenCanvas` | left | matched, with a dump of a worker | common in fingerprinting |
| Module scripts and `import()` | refused | matched | common |
| Streams, `for await`, iterators of browser objects | refused | matched | common |
| A worker from a blob that ends itself | refused | matched | common |
| WebAssembly from a response, or behind a promise | left | matched | common where there is WebAssembly |
| `document.all` | refused | matched | rare, but a known test for a fake browser |
| Custom elements, named access, `crypto`, storage and IndexedDB, unhandled rejections, navigator and screen reads, recursion to a full stack, 2.5 MB of obfuscated code | matched | matched | |
| The pixels of a canvas (`getImageData`) | left | matched, when a browser with `0046` recorded them | common in fingerprinting |
| Whether an array of the browser is frozen (`navigator.languages`) | left | matched, when a browser with `0046` recorded it | rare |

The last column is a judgement of how often sites do it, not a measurement. The last
two rows are gaps of the recorder of v0.6.1: its stream does not hold what the page
read, and no replay can add it.

The real browser found two things that V8's own tests had not, and patch `0050` fixes
both. A page that reads the window of another site crashed a build with debug checks as
it was recorded. And a page that paints over the pixels of an `ImageData` between two
calls left the recording, because the replay made that change too early. With a
`reb-replay` that has `0050`, recordings made before it match as well.

Three more things that no page above does are recorded from V8 patch `0051` on: the
`stack` of a `DOMException`, what an array or a collection has besides its content (the
answer of `RegExp.exec` that a page posted to a worker), and an object with a prototype
the browser chose. V8's own tests alone have shown that.

### What is still refused or left

In the order in which a page is likely to meet it:

1. Two asynchronous WebAssembly compilations at once, in a recording of a browser
   without patch `0044`, and in every complete one: nothing says which ended first.
2. Memory that a second thread writes (`SharedArrayBuffer`), which only a page that is
   cross-origin isolated has. In a recording of a browser without patch `0050` also
   memory the browser keeps and changed in a call that was not given it, when the page
   read it before its next call.
3. A full stack that V8 found in a function of its own, such as `String()` of an object
   whose `toString()` asks for it again. Whether it replays depends on where the
   process had its stack. Plain recursion replays.
4. A module that an import map names, or that has no address.
5. A function the browser compiled itself and that stands in no attribute.
6. A page whose time zone, locale or ICU data changed while it was recorded, or that
   the browser ended in the middle of a step.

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

### Following a dispatcher

To name `pc`, `sp` and `stack` one has to know them first, and in obfuscated code
nobody does. A site can ask for everything instead:

```json
{"schema": "reb-replay-values-v1",
 "javascript": [{"site": {"source_sha256": "...", "anchor_offset": 812,
                          "function_offset": 640}, "follow": true}],
 "wasm": [{"module_sha256": "...", "site": {"dispatch_module_offset": 129},
           "follow": {"most_steps": 4000}}]}
```

`source_sha256` is that of the script's UTF-16 units, the lower byte first, and both
offsets count units: `anchor_offset` is the `source_position` that
`get_recording_dispatchers` gives for the place, and `function_offset` the
`source_start` of its function. V8 pauses at the last place at or before the anchor
where it can. `most_steps` ends the pauses after so many, and the replay goes on.

At each pause the follower reads the variables of the function and of those around
it, `this`, the globals its code uses, what the functions it reaches keep from around
them, and everything below these, the nearest first. In WebAssembly it reads the
locals, the mutable globals, the memories and what the dispatcher picks by. It reads
V8's own fields and allocates nothing there while it walks, so it runs no getter, no
proxy and no other code of the page. It writes what changed since the pause before to
`states.bin`: [the format](../../protocol/vm-states-v1.md) says what that file holds,
and what it leaves out. `replay.json` has, for each such site, how many pauses were
`followed` and how often something was `left_out`.

A memory of WebAssembly is not compared whole. Between two pauses its pages are
read-only; the first write to one faults, and only those pages are compared.

It was checked against pages of our own that log their state themselves. All 1,131
states of a stack machine were equal, all 636 of a register machine in WebAssembly
with its memory, and 23,320 of forty generated machines in one page. Three machines
from two public obfuscators gave the same values as an instrumented copy of them, at
every step. On an Apple M-series Mac a step takes 20 µs for most of these, 110 µs for
a machine with hundreds of decoded strings within reach, and 150 µs in Lua and
QuickJS compiled to WebAssembly with 16 MiB of memory.
`tools/followed_replay_checks.py` holds the checks that CI runs.

## Beside the session

`tools/replay-recording.py` runs the program on a session's recording: on every
stream, one after the other, or on the one `--stream` names.

```sh
python3 tools/replay-recording.py --session "$SESSION" --program "$REPLAY" \
  --global window.json --worker-global worker.json --confirm-offline-execution
```

It prints one line for each stream, with the folder of that replay below it, and
then the count: `matched`, or the verdict with the place and the reason. A stream
the program cannot play does not stop the next one. The exit code is that of the
worst stream. `--worker-global` is the dump for the streams of workers, whose
global is another than the page's. Give it once for each kind the page has: dedicated,
shared and service workers and audio worklets each have a global of their own. The tool
reads in every dump whose global it is and picks the one for the thread. A stream of a
kind that no given dump fits is refused, and the reason names the file to make.

Each replay is stored under `<session>/recording-replays/<n>/`, never under
`recording/` or in the event store. `replay.json` is the program's report, and
`run.json` the launcher's: the stream, the verdict, the place and what the program
was isolated from.

**Reading one.** The backend finds the folders. `list_recording_streams` lists them
under `replays`, each with its number, the stream it played and its verdict. The
same read, `get_recording_functions`, `get_recording_steps`,
`get_recording_site_executions`, `get_recording_dispatchers` and
`get_recording_function_source` take
`replay=<n>` and answer from the stream that replay wrote. That is how the steps of
a page that was recorded light are read. Such an answer always has `replay`, with
`derived: true` and the verdict: nothing in it was captured from the page. Below a
verdict other than `matched`, only what comes before `agreed_to_word` (a word of the
recording) is known to be what the page did. A replay without a verdict is listed
and never read. The stream keeps the number it has in the recording; its words and
steps are counted anew. `locate_recording_event` takes no `replay`: the browser's
copies of events are in the recording alone.

## A light recording

A light recording (stream version 2 or 3,
[the light stream](../../protocol/native-recording-stream-v1.md#the-light-stream))
holds what came into the page from outside and none of its steps. That is what
makes it cheap to record. The replay takes the same way with the same inputs and
records every step of its own run, so what it writes under `recording/` is a
complete stream of version 1. Every reader of a complete recording takes it:
`get_recording_steps`, `get_recording_functions`, `get_recording_dispatchers`,
and the values at each dispatch.

That stream can be replayed again, with one exception. V8 itself settles the
promises of the page's asynchronous WebAssembly calls, a light recording of version
3 leaves that out, and so does its replay. Play the light recording again instead.

### How it is played

- **Inputs.** The records are fed as those of a complete stream are.
- **Scripts.** The numbers of the two runs differ. A script of the replay is the
  one of the recording with the same text, name and origin. `replay.json` lists
  the pairs under `light.scripts`.
- **A stack overflow** is thrown when as many functions of the page are on the
  stack as the recording says, whatever the size of a frame here.
- **Microtasks of the browser.** A light stream does not say where one ends. What
  the browser did after a microtask began is taken as its work until page code
  runs that was next in the queue. `light.microtasks_without_an_end` counts them.
- **WebAssembly behind a promise.** Version 3 numbers the page's calls of
  `compile`, `compileStreaming`, `instantiate` and `instantiateStreaming`. V8
  holds what it made for each, and goes on with a call only when the recording
  did, so several that compile at once end in the recorded order. The module or
  instance the browser then hands over is the one of that call. A module that no
  call of the page made is compiled from the bytes in the stream. Version 2 says
  none of this, so what V8 made first is handed over first, and
  `light.wasm_objects_without_a_name` counts the objects the recording did not
  name.

### What is compared

`replay.json` has `"compares": "inputs and call places"`, and under `light` how
many of each:

- every outside input record, in order and value by value. The records the page
  causes are among them: which function of the browser it called, with which
  arguments, and what an entry of the browser gave back;
- **the place of each call**: script, function and instruction, whether the code
  that called had been compiled or not;
- the SHA-256 of each WebAssembly module that crosses, where the stream has it.

A run that differs is `left` at the first record or place that does, with both
places in the text: `the page called the browser from another place: the function
at 36 of script 3, bytecode offset 227 in the recording, and ... offset 226 in the
replay`.

**A light `matched` says less than a full one.** An input that differs and changes
no later call, no argument, no answer and no place is not seen. Neither is one that
only goes into an object which the browser reads later without a call. The `body` in
the options of a `fetch` is such an object: no recording holds what the browser read
there, so a light replay cannot say that it sent the same.

One case is known where that hid another run. A recording of v0.6.1 does not say that
an array was frozen, and a page that asked took another way in its replay, sent
another body, and matched. So a light recording of version 2 in which the page got an
array from the browser is `matched_incomplete` at best, and `recording_lacks` says
why. A browser with patch `0046` records it. With the same browser build, the same
inputs and nothing marked as not held no other way is known, but the replay alone
does not prove it, as it does for a complete recording. The digests of the chunk files
are checked first here too.

What the recording does not hold ends the replay by name, as it does for a
complete one. The `stack` of an error is different: V8 makes one here too, and
the page gets that. Where the recording does not hold the text (version 2 never
does, version 3 not when the browser gave one that looks like V8's),
`recording_lacks` says how many, and the verdict is `matched_incomplete`. The
steps after the last record of a stream that was cut are the replay's own: there
is nothing left to compare them with.

### How it is checked

V8's test programs are recorded light in compiled code, and once more complete with
the same inputs. CI plays each light recording, compares the stream the replay wrote
with the complete one word by word, and replays that stream again
(`tools/check-native-replays.py`). It also breaks light recordings: a changed input,
a missing call, another instruction, a missing script.

The seven owned pages of `tools/first-real-recording.py` were recorded light with
v0.6.1 (version 2). Every record and every place of all their streams matched, those
of the worker and of the frame of another site included. On four of the pages the
verdict is `matched_incomplete` for a reason the recorder gave: a page process had
claimed no ring. The program was made of these sources and the V8 of v0.6.1, which
lacks patches `0043` (a test) and `0044`. No browser has written version 3 yet: only
the recordings of V8's tests above are of that version. The program that ships with
the next browser has to show both again.

A worker's stream is played like a page's, with a dump of a worker's global.
