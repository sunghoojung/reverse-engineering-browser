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
second product with its own V8. Origin Trace of a release carries the one of its
browser, with `replay-program.json`, which names the browser, the V8 patches, the digest
of the sources and every file
([the replay program of a release](../development/paired-release.md#the-replay-program)). A program of another build can still play a recording,
and a match is a match. When it left or refused one, `why` says that the program was not
built from the sources of the browser that made the recording: look for the `reb-replay` of
that build before anything else. `sources` in `replay.json` has the two
[digests](../../protocol/native-recording-stream-v1.md#the-digest-of-the-sources), the
recording's `null` when its browser wrote none.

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
do not start a replay by hand.

There is no other input. Script and Wasm module text come from the stream's own
blobs, by digest.

| Output | What it is |
| --- | --- |
| `recording/` | The replay's own complete recording, in the format of the original, so the existing reader indexes it |
| `states.bin` | With a recipe: what stands at its places, at each pause |
| `replay.json` | The verdict and what it rests on |
| `values.jsonl` | The [values](#the-lines) a recipe names, one line for each pause. The launcher makes it of `states.bin` when the program has ended |

## What "matched" means

This is about a complete recording. A light one holds less, so its replay
[compares less](#what-is-compared).

The replay records itself. Its stream is compared with the recording while it
runs, word by word, and the run **matched** only when every word was compared and
both ended together. Three kinds of words are left out of the comparison, and
counted in `replay.json`:

- the recorder's own clock (`stream_begin`, `time`, `task_begin`, `checkpoint`);
- of the record of a [full stack](../../protocol/native-recording-stream-v1.md#where-the-stack-ran-out)
  what the machine and the compiler say: the bytes used, the limit, the room that was left,
  and which variables were kept;
- the flag hash in `stream_begin`, which is reported when it differs.

| Verdict | Exit code | Meaning |
| --- | --- | --- |
| `matched` | 0 | The same run. The values are the live run's |
| `left` | 3 | A word differs. The verdict names the first one, the record it is in and the page code that was running. [What was read](#the-lines) is kept, and each state says whether all before it agreed |
| `refused` | 4 | The replay cannot go on, or cannot start, and says at which word and why |
| `matched_incomplete` | 5 | Every word the recording holds matched, and the stream is not whole, or the page read [something it does not say](#the-first-line-of-a-stack): [see below](#when-a-match-is-whole). `recording_lacks` says why |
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
`buffers_with_unrecorded_writes` counts the buffers whose later changes the
recorder does not see: those it could not watch, and those the page let go of
while the browser still held their memory. A value read from one can differ under
`matched`. Recordings of before V8 patch `0053` have a mark for every buffer the
page let go of, so the count is higher for them than it has to be.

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
- memory that the page got and this machine has not. What the page was refused, the
  replay refuses it too;
- a full stack in a complete recording of a browser without V8 patch `0054`, when the page
  met it while entering a function and the replay runs out at one of V8's earlier checks
  instead. Which check a recorded page reached depends on how its process was laid
  out, so one program's recordings can replay and another's be refused;
- a full stack in one of V8's own functions, when a
  [development build](../../protocol/native-recording-stream-v1.md#where-the-stack-ran-out)
  of the browser made the recording and says how much room there was in an older form;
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

It never makes up a value. A default one would send the page another way, and the
difference would show up somewhere unrelated.

### Where the recording leaves a choice

A recording names an object when it crosses between page and browser, and says what
each did with it. In a few places that fits more than one thing the page has. The
replay then goes on with one of them, and what follows in the recording is the check:
a wrong choice that changes a step, a call or a value that crosses is `left`. A light
recording has no steps, so there a wrong one can stay unseen when it changes only what
page code keeps to itself. `guesses` in `replay.json` says which choices were made, how
often and at which word first, and so do the printed lines. An empty list means that
each of the first eleven rows was certain wherever it came up, but for the one case that
the first row says. For the other rows no choice is listed.

| The recording does not say | The replay takes | In `guesses` |
| --- | --- | --- |
| Which proxy the browser asked, when several have the same trap | The one that the page gave in this call, as an argument or nearest in one. Else the last that the browser got | unless exactly one was given in this call. The browser could still ask another that it kept from an earlier one |
| Which getter the browser read, when several of an object have the same text | The one whose name it asked for before. Else the names in the order the browser reads such options | when there is no name |
| Which module a script imported by a name of the page's import map, or when the page has a map at all | The one that the same script got by that name. Else the one that runs for the first time while the page waits, else the one that another script got, else one whose address ends the same | unless the same script got it |
| Whose buffer the browser detached | One of its own, as when it hands on a part of a stream | always |
| Which promise of its own the browser waited for, when no record settles it | What its last wait in the same call gave | always |
| Whether a promise that the browser returned after a wait, and that no record settles, is what the wait gave or one of its own that it never settled | What the same function returned at other times. Else what the wait gave, unless the browser waited for page code it had asked for a part, or for a promise that was done already | always |
| Whether a WebAssembly module that the browser hands over is a copy of one the page has, when the recording gave the page's own no number before | A copy of the page's own, when it has the same bytes | always |
| Which of several asynchronous compilations of the same bytes was over, or which that failed with the same message, in a complete recording. A light one has them in V8's order | The one the page asked for first | always |
| Which `Atomics.waitAsync` ran out of time, when several could | The one whose time was over first | always |
| Which error the browser was told of, when the recording ends before the script or listener that threw does | The next error the recording names | always |
| Whether V8 asked an object that the page threw for its text, in a light recording. It does when the browser has it report the error, as `window.onerror` hears it | It did for what a script or a listener of an event threw, and did not for what another function threw | when the page wrote the `toString` that V8 would call |
| Which window a task of the browser is about, when it names no object | That of the next object it touches. For a module or the handler in an attribute, the next one with a document | no |
| Which window's constructor the browser handed over, when several have one of that name | That of the window which gets the next object of it. Else another that has no number in the recording yet, else one that has | no |
| Which property the browser read, when a getter answered and no other record followed | None by name. The getter of the recording runs for the object that was asked, which is all that the page can see | no |
| That the browser listed the names of an object, or made a text of a location | V8's questions about it are answered by the same act | no |
| Which property the browser asked a descriptor of | The one it reads next, else the next in the order of the object's names, which is how the browser goes through headers and other records | no |
| When the browser made an error or a date that the page gets later | An error: in the call with the frames its `stack` has. A date: as the page gets it | no |
| What the console read of an object | What V8's inspector reads for that call | no |
| When a window became one of another process | When its page left, if later uses are answered as for another site | no |
| Which regular expression the browser used on its own | None that the page can see: it runs in a realm of the replay's own | no |
| Where a microtask of the browser ended, in a light recording | [Below](#how-it-is-played) | `light.microtasks_without_an_end` |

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
| An object with access checks, such as a cross-origin window | made with nothing in it. At each use the page gets what the recording shows the browser answering, also the `SecurityError` for what it may not read |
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
has 124 more, each with something that pages of real sites do. The first 28 were recorded with
the v0.6.1 browser, complete and light, and replayed with the `reb-replay` that came
with it and with one made of the same V8 and the sources of patch `0046`. Then a browser
with patches `0043` to `0046` and `0050` recorded the 28 and the seven, and its
`reb-replay` matched all 35, complete and light. No page of a real site was opened.
The next 95 pages came with patch `0053` and are [below](#what-patch-0053-added). The last,
`guest`, is a VM with registers whose program goes back, in which a job that
[looks for VMs](vm-states-v1.md) has to find one.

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

The last column is a judgement of how often sites do it, not a measurement. In this table the last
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

### What patch 0053 added

The next 95 pages are larger: each stands for a group of pages, such as a bundled
application, a form, a map or a challenge. Development browsers with the patches up to `0043`
and up to `0046` recorded them, complete and light. The `reb-replay` of the second one matched 10
of the first 43. With `0053` it matches all 95 but six, which need a recording of a browser with
patches `0051` and `0053`: `loaders`, `scheduler`, `challenge`, `codec`, `traced`, and
`requests`, which is `matched_incomplete` for the
[first line of a stack](#the-first-line-of-a-stack).

The first 43:

| What the page does | Before `0053` | Pages |
| --- | --- | --- |
| A bundler's module loader, hydration, a library with a virtual DOM, a consent dialog, an editor, a tree, dates and formats, `XMLHttpRequest`, `document.write`, a shared worker | matched | `bundler`, `hydration`, `library`, `consent`, `editor`, `tree`, `dates`, `old-requests`, `written`, `shared-worker` |
| An error nobody catches, and the page's handler for it | left | `errors` |
| Options and records with getters or proxies: the headers of a `fetch`, an observer's options | refused | `records`, `option-getters`, `requests`, `analytics` |
| `isTrusted` of an event, `new Image()` | left | `new-elements` |
| Several documents in one window: a link, a reload, the way back | refused | `navigate`, `back` |
| A second window of the site that does work of its own, a sandboxed frame, and a frame that moves to another process | refused or left | `second-frame`, `widgets` |
| Streams piped through a `TransformStream`, byte streams, the files of the page's own folder | refused | `pipes`, `files` |
| Routes matched by `URLPattern`, a field's `pattern` | refused | `router`, `forms` |
| Lists the browser watches, such as `adoptedStyleSheets` | refused | `components` |
| Errors and dates the browser makes before the page gets them: a `fetch` that fails, an aborted signal, an `IndexedDB` read, a message | refused or left | `live-news`, `database`, `transfers`, `pool` |
| Objects of the page given to the console | refused or left | `wrapped`, `policy` |
| Every name on `window`, or every property of a style | refused | `probe`, `motion` |
| Players, WebRTC with itself, map tiles in canvases and workers | refused or left | `media`, `peers`, `tiles` |
| WebAssembly memory that grows, called through generated glue | refused | `glue` |
| Modules by name of an import map, imported twice, or made of JSON | refused | `reactive`, `loaders` |
| A service worker, an audio worklet | refused | `service-worker`, `audio-worklet` |
| Tasks with priorities, a scheduler, `AbortSignal.any` | left | `scheduler` |
| A challenge of our own: canvas, WebGL, audio, fonts, a worker and WebAssembly behind an interpreter | left | `challenge` |

The 52 after them came in rounds. What stopped the player in one round was fixed before
the next, until a round of new pages brought nothing new. The `reb-replay` of before
`0053` never played them.

| What the page does | Pages |
| --- | --- |
| A chat over a socket, a feed without an end, a large file sent in parts, streams that go to a worker or still wait when the page is done | `socket`, `feed`, `uploaded`, `exchanged`, `endless` |
| Charts, scenes, games, documents of other kinds, frames and sound in codecs, a picture filmed and cut, a synthesizer | `chart`, `shaded`, `game`, `drawn`, `codec`, `filmed`, `sounds` |
| Moving parts, popovers, dialogs and view transitions, a floating menu, a tour, a list sorted by hand, an editor that draws its own text | `staged`, `disclosed`, `guided`, `caret` |
| Tables and reports over many rows, templates turned into functions, a shop with its tag manager | `grid`, `bulk`, `templated`, `shop` |
| Older code: a page of fifteen years ago, polyfills, code made for older browsers | `older`, `polyfilled`, `observed` |
| What came last to the language and the platform | `language`, `wired`, `wasm-new` |
| Frames and windows: written by the page, each in a sandbox, an advertisement, frames that use each other's things, two windows that take turns, the same modules in three windows | `slots`, `sandboxed`, `advert`, `windows`, `tabs`, `doubled` |
| Two versions of one library, modules that ask for each other, wait and fail | `scoped`, `cycles` |
| Addresses, the data of a form, text of other kinds | `addressed` |
| Workers: used like an object of the page, one module shared out to several, a site that works without a network | `remote`, `threads`, `installed`, `offline` |
| WebAssembly modules that share memory, functions and numbers, several compiled at once, `Atomics.waitAsync` | `linked`, `threads`, `detected` |
| Code that guards itself, programs kept as text, functions of the browser replaced, errors taken apart, work that proves something | `guarded`, `packed`, `zoned`, `traced`, `proof` |
| What a page asks of the device and of the browser, sign-in, signed and secret tokens | `device`, `detected`, `signin`, `signed` |
| A page that measures itself, writes a visit down and plays it again, or holds things weakly | `measured`, `watched`, `forgotten` |

Small pages of a tester then found ordinary calls that fail and that no page above has. Each
left the recording, complete and light, and plays now, with recordings of older browsers too:

- A page that asks whether a frame is of its own origin, `try { frame.contentWindow.document }
  catch {}`, reads a name of its location, or lists what it has: the browser's
  `SecurityError`. Also a frame with a `data:` address that the page reads from or posts to.
- A promise that the browser rejects, in an arrow function with nothing but that call, such as
  `() => crypto.subtle.digest('none', bytes)`: the function is in the `stack`.
- A method that gives a promise, on an object it is not for, such as
  `Response.prototype.json.call({})`. It answers a rejected promise and throws nothing.
- An error that page code throws and that comes back to the page through the browser: from a
  getter of an options object, the `toString` of an argument, a `NodeFilter`, the constructor of
  an element, or an event's listener, which `window.onerror` hears. The page gets the
  object it threw. So does `signal.throwIfAborted()`.
- What is too deep for the browser, such as a list in a list in a list that the page gives to
  `structuredClone()`.

### What is still refused or left

In the order in which a page is likely to meet it:

1. Two asynchronous WebAssembly compilations at once, in a light recording of a browser
   without patch `0044`: nothing says which ended first.
2. Memory that a second thread can write (`SharedArrayBuffer`), which only a page that is
   cross-origin isolated has, from where the page posts it on. Shared memory that stays
   with one thread plays. In a recording of a browser without patch `0050` also
   memory the browser keeps and changed in a call that was not given it, when the page
   read it before its next call.
3. In a recording of a browser without patch `0054`, a full stack that V8 found in a
   function of its own, such as `Math.max(...list)` with a long list, and one with functions
   of WebAssembly on it. The recording does not say which call it was, so a light one is
   `matched_incomplete`, and in a complete one it depends on where the process had its stack.
   Recursion of the page's own functions in JavaScript replays. A newer recording says it, and
   plays.
4. A module of JSON, text or a style sheet, in a recording of a browser without patch
   `0053`: the recording does not hold what it exports.
5. A function the browser compiled itself and that stands in no attribute.
6. A page whose time zone, locale or ICU data changed while it was recorded, or that
   the browser ended in the middle of a step.
7. In a recording of a browser without patch `0051`, a page that uses the `stack` of a
   `DOMException`, such as the reason of an aborted signal. In a newer one it plays, also
   where the page aborted the signal itself and reads the reason in another function. In one without `0053`, a page
   that reads all properties of an object the browser made with a getter among them,
   such as `window.CSS`.
8. A worker that the page ended in the middle of a loop, in a light recording, is
   `matched_incomplete`: nothing says how far the loop had come.
9. A light recording of a page that first reads `error.stack` with almost no stack left. V8
   had no room to find the lines of its functions then, and the page got `<anonymous>:1:1`
   for lines that the replay knows. A page that uses that text is `left` there, and one that
   only keeps it has the text of the replay. A complete recording plays it.
10. A complete recording of a page that finds to the single bracket how deep V8's parser
    gets before its stack is full, by trying code that is nested deeper and less deep. The
    replay is `left` where one of the tries came out otherwise. A light recording of the same
    page plays, and so do both of a page that nests code far too deep.

### The first line of a stack

V8 writes the first line of an error's `stack` when the page asks for it, from the
message the error was made with. For many errors of the browser that is not the
`message` the page sees: `new URL('::')` throws `Failed to construct 'URL': Invalid URL`,
and its stack starts with `TypeError: Invalid URL`. The errors of
`document.createElement()`, `fetch()` and `Response.json()` are like it.

From patch `0053` on the recording says that message, and the replay makes the error with
it. A recording of an older browser does not. When its page reads such a stack, the replay
gives the page the text it makes from `message`, which has the right frames and most likely the
wrong first line. The verdict is then `matched_incomplete` at best, `recording_lacks` says
"the text of the stack of an error the browser made" and how many, and every
state from there on says `"agreed": false`. A page that never reads such a stack is `matched`
as before.

## Values

A recipe says where the replay pauses and what to read there:

```json
{"schema": "reb-replay-values-v1",
 "javascript": [{"site": {"source_sha256": "...", "anchor_offset": 812},
                 "names": ["pc", "sp", "stack", "this"]}],
 "wasm": [{"module_sha256": "...", "site": {"dispatch_module_offset": 129},
           "locals": [3, 2], "globals": [0],
           "memory": [{"memory_index": 0, "base": {"kind": "local", "local_index": 2},
                       "adjustment": 1020, "length": 4, "width": 4}]}]}
```

A `site` is one of the JavaScript dispatch site file
([v1](../../protocol/native-js-dispatch-sites-v1.schema.json)) or of the Wasm guest
adapter ([v2](../../protocol/native-wasm-guest-adapter-v2.schema.json)).
`source_sha256` is that of the script's UTF-16 units, the lower byte first, and the
offset counts units.

- `names` are variables as the code at that place sees them: its own, those of the
  functions around it, those at the top of a script, those of a `with`, and globals.
  `this` is a name too.
- `locals` and `globals` go by number, the imported ones first. `memory` is up to
  65,536 bytes from an address that is a constant, a local, or found by a way through
  memory, as in the adapter.
- A Wasm site that has the adapter's `pc`, `bytecode` and `opcode` gives the bookmark
  and the opcode as well.

The launcher checks the recipe before anything runs, and refuses one with a key that no
recipe has.

**Where it pauses.** The pause is V8's own breakpoint. It sits in a copy of the
bytecode, so the stream does not change. In JavaScript V8 can pause at statements and
calls, and it takes the last such place at or before the offset, in the same function:
all that the choice decides comes later. For a chain such as `if (op === 0) ... else if
(op === 1) ...` give the first comparison. In WebAssembly it pauses at the instruction.

A page can compile the same text again and again, with `eval` or a new `<script>`. Every
copy is read, and `copies` counts them.

V8 is not told that a debugger is there. One that it knows of makes `await` run another
way, and a page that waits would leave its recording. So the verdict is the same with a
recipe and without.

### The lines

`values.jsonl` is UTF-8, and each line is JSON as
[RFC 8259](https://www.rfc-editor.org/rfc/rfc8259) has it. The first line says what the
rest is of:

```json
{"schema": "reb-replayed-values-v1", "verdict": "matched", "sites": [
  {"site": 0, "language": "javascript", "sha256": "...", "names": ["pc", "stack"],
   "follow": false, "found": true, "copies": 1, "asked": 812, "offset": 806,
   "states": 1131, "left_out": 0, "problem": ""}]}
```

It is one line in the file. The places are numbered through the recipe, JavaScript
first. `sha256` is the recipe's, of the script or the module. `names` are those of the
values in each line: for WebAssembly `bookmark` and `opcode` where the site has them,
then `local 3`, `range 0` and `global 0`, in that order of kinds. `found` is false when
the replay had no such script or module, or V8 could not pause there; `problem` says
why. `offset` is where it paused.

Each other line is a state:

```json
{"site": 0, "step": 0, "word": 4120, "bits": 6, "agreed": true, "values": [1, [-7, "a"]]}
```

| Key | What it is |
| --- | --- |
| `step` | The number of the state in `states.bin`, from 0. Places that `follow` count too and have no line |
| `word`, `bits` | Where it stands in the stream the replay wrote |
| `agreed` | Whether all that the two runs wrote before this state is the same, and the page had read nothing that [the recording does not say](#the-first-line-of-a-stack). After `matched` it is true for each. Only `matched` proves the values: an input that differs shows at the next decision, call or input it changes, and not before |
| `values` | One for each of `names` |

A last line `{"cut": "...", "states": 5000}` stands there when the file does not hold
every state, with the reason: it would be larger than 1 GiB, the disk is nearly full,
`--seconds` were over, or `states.bin` ends early because the replay was stopped.
`python3 tools/replay_values.py <folder of the replay>` prints the lines of any replay
again, without such a limit.

A number, a text, `true`, `false`, `null` and an array of the page stand as in JSON.
**Every JSON object is a description of something else, and its `is` says of what.** So
nothing of the page can be taken for a mark of the reader.

| `is` | What it is, and its other keys |
| --- | --- |
| `undefined` | |
| `number` | One that JSON has not: `value` is `"NaN"`, `"Infinity"`, `"-Infinity"` or `"-0"` |
| `string` | A text with half of a surrogate pair: `utf16` has its units |
| `bigint` | `value` is a text: decimal digits, or `0x` and hexadecimal ones above 64 bits |
| `symbol` | `description` |
| `function` | `name`, and `properties` when it has some |
| `object` | `properties`, in the order the page sees |
| `array` | One that is no plain list: `items`, with `{"is": "hole"}` where nothing stands; `length` when it is another than theirs; `far`, a list of `[number, item]`, behind a gap of 1,024; `properties` |
| `Map`, `WeakMap` | `entries`, each `[key, value]`: texts first, then whole numbers. An entry with another key has its number for a third item |
| `Set`, `Arguments`, `ArrayBuffer`, `DataView`, `Uint8Array` and the other typed arrays | `items` |
| `Date`, `Number`, `String`, `Boolean`, `BigInt`, `Symbol` | An object of the page around a `value`. That of a `Date` is its time in milliseconds |
| `RegExp` | `source`, `flags` |
| `Proxy`, `BoundFunction` | `target` |
| `Error` | `properties` |
| `Promise`, `Generator`, `WeakSet`, `WeakRef` | What they hold is not read |
| `same` | The object that stands at `as` already, by a way from one of `names` such as `["stack", 0]` |
| `getter` | Reading it would run code of the page |
| `browser object` | `class`. Its content is the browser's |
| `int64`, `v128`, `funcref`, `externref` | Values of WebAssembly. `value` is a text: decimal digits, and for `v128` one number of 32 hexadecimal digits |
| `absent` | No variable of this name is there. In WebAssembly: no such local or global, or an address outside of the memory |
| `not set yet` | A `let`, `const` or `class` before its line ran |
| `not kept` | A variable that no code left can use, so V8 did not keep its value |
| `left out` | More than 20,000 objects at one state |
| `other` | Something else, whose content is not read |

Beside these an object can have:

- `class`, the name of its class when that is another than `is`;
- `others`, a list of `[key, value]`, for keys that are no JSON text: a private field
  `{"is": "private", "name": "#key"}`, a symbol, or a text with half of a surrogate pair;
- `same_bytes_as` in place of `items`, when a buffer of 4,096 bytes or more is seen by
  several views;
- `deeper`, which is true for one that stands more than 30 objects deep and is not
  opened. `tools/replay_values.py --deepest 200` opens more.

A name in `values` always has the value the code would see, or one of the marks above.
What no name holds, such as the `code[pc++]` inside `switch (code[pc++])`, cannot be
asked for; `code` and `pc` give it.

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

`anchor_offset` is the `source_position` that `get_recording_dispatchers` gives for the
place, and `function_offset` the `source_start` of its function. `most_steps` ends the
pauses after so many, and the replay goes on.

At each pause the follower reads the variables of the function and of those around
it, `this`, the globals its code uses, what the functions it reaches keep from around
them, and everything below these, the nearest first. In WebAssembly it reads the
locals, the globals, the memories and what the dispatcher picks by. It reads
V8's own fields and allocates nothing there while it walks, so it runs no getter, no
proxy and no other code of the page. It writes what changed since the pause before to
`states.bin`: [the format](../../protocol/vm-states-v1.md) says what that file holds,
and what it leaves out. Places with `names` are read by the same code, from those
variables on. `replay.json` has, for each site, how many pauses were `followed` and how
often something was `left_out`.

A memory of WebAssembly is not compared whole. Between two pauses its pages are
read-only; the first write to one faults, and only those pages are compared.

It was checked against pages of our own that log their state themselves. All 1,131
states of a stack machine were equal, all 636 of a register machine in WebAssembly
with its memory, and 23,320 of forty generated machines in one page. Three machines
from two public obfuscators gave the same values as an instrumented copy of them, at
every step. On an Apple M-series Mac a step takes 20 µs for most of these, 110 µs for
a machine with hundreds of decoded strings within reach, and 150 µs in Lua and
QuickJS compiled to WebAssembly with 16 MiB of memory.
`tools/followed_replay_checks.py` holds the checks that CI runs, and
`tools/named_replay_checks.py` those of the places with `names`. Each compares every
value with what the page logged itself, for a complete and a light recording of it.

Origin Trace writes such recipes itself and works out which of the values are the
registers, the stack and the memory: [the states of a guest VM](vm-states-v1.md).

## Beside the session

`tools/replay-recording.py` runs the program on a session's recording: on every
stream, one after the other, or on the one `--stream` names.

```sh
python3 tools/replay-recording.py --session "$SESSION" --program "$REPLAY" \
  --global full.json --worker-global worker.json --confirm-offline-execution
```

It prints one line for each stream, with the folder of that replay below it, and
then the count: `matched`, or the verdict with the place and the reason. A stream
the program cannot play does not stop the next one. The exit code is that of the
worst stream. `--worker-global` is the dump for the streams of workers, whose
global is another than the page's. Give it once for each kind the page has: dedicated,
shared and service workers and audio worklets each have a global of their own. The tool
reads in every dump whose global it is and picks the one for the thread. A stream of a
kind that no given dump fits is refused, and the reason names the file to make.

A replay without a verdict stays, with `program.log`, for whoever looks into why, and
so does one that the program refused. `--discard-failed` removes both. `--owner-pid`
ends the run when that process is no longer its parent: a caller that is killed leaves
no program running. It also prints the folder first, so that the caller can remove it
when the launcher is the one that was killed. The backend passes both.

On macOS the program can read the recording, its own folder, itself, and the two files
of V8 that the browser's build leaves beside it, `icudtl.dat` and `snapshot_blob.bin`.
It needs these: without them it refuses the recording. Nothing else that stands beside
it can be read, so it may stand in any folder.

With `--values` it also prints how often each place was read and where, or why it was
not, how many states come after the last thing that agreed, and which places no stream
had. The verdict and the exit code stay those of the replay. For places with `names` it
needs `replay_values.py` and `vm_states.py` beside it; a recipe that only follows
dispatchers does not.

Each replay is stored under `<session>/recording-replays/<n>/`, never under
`recording/` or in the event store. `replay.json` is the program's report, and
`run.json` the launcher's: the stream, the verdict, the place, what the program
was isolated from, and how many states `values.jsonl` holds.

**Reading one.** The backend finds the folders. `list_recording_streams` lists them
under `replays`, each with its number, the stream it played and its verdict. The
same read, `get_recording_functions`, `get_recording_steps`,
`get_recording_site_executions`, `get_recording_dispatchers` and
`get_recording_function_source` take
`replay=<n>` and answer from the stream that replay wrote. `get_recording_values`
gives the rows of its `values.jsonl`, each with the step it belongs to. That is how the
steps of a page that was recorded light are read. Such an answer always has `replay`, with
`derived: true` and the verdict: nothing in it was captured from the page. Below a
verdict other than `matched`, only what comes before `agreed_to_word` (a word of the
recording) is known to be what the page did. For a replay that `left` or was `refused`
the answer gives that place in the replay's own count too, `proven_to_step`, is never
`complete` and says why in `incomplete`. A replay without a verdict is listed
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
- **A full stack** is where the recording says, whatever the size of a frame here: with
  as many functions of the page on the stack, at the same places, and the same values in the
  innermost one. When it was one of V8's own functions that found no room, the replay
  leaves it as much as it had below the frame of the function that called it. So it takes as
  many arguments before it throws, and V8 comes as far in it and calls the page as often.
  Compiled code asks other functions of V8's for the same instruction, and some need more room
  than those the replay asks, such as `instanceof` in a `catch` right where the stack was full.
  With next to no room the first check in any of them fails, so there the replay leaves none.
  With a little more it goes back to the instruction when V8's function came to its end, and
  ends it as the recording did.
  The frames of V8's own functions have the same size only in a program of the same build, and
  on x64 the same check can be 8 bytes deeper or less deep. So the replay may run out at
  another check of the same call. That is no other answer where the call left nothing that the
  page can see, as with `instanceof`, a function that only reads, and a literal.
  `recording_lacks` counts the others, those where V8 had called the page before, and, in a
  light recording, those where it does not say which of several calls it was.
- **Memory** is refused where the recording says that it was, by the number of the
  request. Everything else that the page asked for it gets. Memory that the page does not
  write to takes none here.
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
why. A browser with patch `0046` records it.

One way stays, and leaves no mark. V8's optimizing compilers do not run in a replay, and in
[a few cases](../../protocol/native-recording-stream-v1.md#the-light-stream) they answer the
page otherwise than its interpreter: what `f.arguments` and `f.caller.arguments` say after
the function wrote to a parameter, and the sign and payload of a NaN that a typed array
shows. Neither is in a light recording, because the page asks nobody outside of V8. A page
that acts on one of them, such as one that hashes the bytes of a `-NaN` in a hot loop, can
take another way in its replay. When that changes a call or a value that crosses, the
replay is `left`. When it does not, it is `matched` with that value wrong. A complete
recording runs without these compilers and has no such case. So `matched` of a light
recording means that nothing which the browser and the page told each other differs, and not
that no value inside the page can.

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
