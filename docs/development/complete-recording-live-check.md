# Complete recording: the live check after the Brave build

Complete recording stores every page thread's stream of words on disk without
dropping one, and checks the files when the session ends
([contract](../../protocol/native-recording-stream-v1.md), [recorder](../../services/recorder/README.md)).
Everything except the Brave half is proved on the host by `make check`. This
page is what to run once a Brave built from this checkout exists, to prove the
half only a Brave build can prove (the list is under "What only a Brave build
proves" in the [Brave integration](../../browser/integration/brave/README.md#native-recording-stream-opt-in-in-progress)).

Use a page you own or are authorized to test, never a public page you only
watch ([SAFETY.md](../../SAFETY.md)). The page runs much slower, a script can
notice that, and a busy page can fill the disk: the recorder stops before less
than the artifact receiver's reserve (4 GiB by default) stays free, and the
recording says so.

## Start with one command

`tools/first-real-recording.py` asks the two questions that matter first: does a
real page record completely, and does the recording replay as the same run? It
serves its own pages on 127.0.0.1 and opens nothing else: plain JavaScript with
clock and random reads, a small JavaScript VM, a small Wasm VM with `br_table`,
DOM reads and a click handler (the script calls `click()`, so the input is not
a trusted one), `fetch` with a JSON answer, a dedicated worker, and an iframe of
another site.

**The first real recordings and replays, on 2026-12-22.** All seven pages
recorded complete, every replay `matched`, and the command exited 0. The size of
the recording, and how many times as long the page took as in its ordinary
session:

| Page | Recording | Slower | Replay |
| --- | --- | --- | --- |
| plain | 15.9 MiB | 22.6x | matched |
| JavaScript VM | 13.0 MiB | 17.9x | matched |
| Wasm VM | 13.1 MiB | 9.2x | matched |
| DOM | 3.7 MiB | 4.0x | matched |
| `fetch` | 0.3 MiB | 1.2x | matched |
| worker | 0.6 MiB | 1.1x | matched (both threads) |
| iframe | 0.8 MiB | 0.8x | matched (both frames) |

The browser was a component build with V8 patches to `0042`, Chromium patches to
`0074` and Brave patches to `0028`, on Apple silicon. A day earlier, before a
complete recording left out the Wasm samples, the Wasm VM page took 269.0 MiB and
43.8 times as long.

The whole session's verdict (`get_session_completeness`) is a separate question.
It was `complete_with_named_exclusions` on six pages. The JavaScript VM page
stays `incomplete`: it makes more buffers in one task than the snapshot limit
keeps ([#701](https://github.com/sunghoojung/reverse-engineering-browser/issues/701)).
Its recording and replay do not depend on those snapshots.

The command's judging is
checked with made-up answers (`tools/check-first-real-recording.py`, in
`make check`).

```sh
make broker artifact-receiver recorder recording-verify decoder origin-trace-backend
python3 tools/first-real-recording.py --brave-binary "$REB_BRAVE_BINARY"
```

Each case runs in two sessions with a fresh throwaway profile: an ordinary one,
for the page's own answer and time, and a complete recording. A case passes only
when the page gave the same fixed result in both, the verifier's report
(`get_session_completeness`) and the decoder (`list_recording_streams`) both say
complete with every outside input held, the page's threads each have a stream,
and every replay asked for matched. Exit code 0 means every selected case passed,
1 that one failed, 2 that one could not run. The table is also written to
`report.json` in a new folder under `~/reb-first-recording` (`--sessions-root`),
and only the sessions of failed cases are kept there.

| Option | What it does |
| --- | --- |
| `--case NAME` | Run one case, of the seven (`plain`, `js-vm`, `wasm-vm`, `dom`, `fetch`, `worker`, `iframe`) or of the site shapes, repeatable |
| `--site-shapes` | Run the [site shapes](#the-site-shapes) instead of the seven |
| `--replay-program PATH` | Replay the page's streams with `tools/replay-recording.py` and this `reb-replay`. It runs the recorded code of these owned pages again. Without it, replay is not checked |
| `--replay-global PATH` | The `tools/global-shape` dump of the browser under test, passed to the replay |
| `--replay-worker-global PATH` | The dump of a worker's global, for the streams of its kind of worker, repeatable. Without any they get the other dump |
| `--light` | A light recording instead ([below](#the-light-recording)). A case passes when nothing failed and every outside input is held; it shows as `inputs held`, never `complete`. With `--replay-program` the replay is checked too; the program must have V8 patch `0045` |

### The site shapes

`--site-shapes` runs 124 small pages, one for each thing that pages of real sites do
and the seven do not. The first 28 do one thing each: frames of the same and of
another site, timers, observers, custom elements, modules with `import()`, streams,
storage, canvas and WebGL reads, 2.5 MB of obfuscated code, and more. The next 95
stand for groups of pages: a bundled application, hydration, analytics, a consent
dialog, forms, players, maps, a challenge of our own
([the list](../product/replay-tool-v1.md#pages-of-real-sites)). The last, `guest`, is a VM
that the job for VM states has to find. Run them after the seven, with `--replay-program` and the dumps, once complete and once with `--light`.
The program must have V8 patch `0053`. Make the dumps with this checkout, or
`unnamed`, `canvas`, `probe` and `worker-global` do not match:

```sh
node tools/global-shape/collect.mjs --browser "$REB_BRAVE_BINARY" --out "$HOME/reb-shape" --constants
node tools/global-shape/collect.mjs --browser "$REB_BRAVE_BINARY" --out "$HOME/reb-shape-full" --page full --constants
# --replay-global "$HOME/reb-shape/bare.json", and --replay-worker-global once for each kind of worker:
# worker.json, shared-worker.json, service-worker.json and audio-worklet.json in "$HOME/reb-shape-full"
```

The browser must have V8 patches `0044`, `0046`, `0050`, `0051` and `0053` for all of
them to pass. Without `0050` a build with V8's debug checks crashes on `other-site` as
it records. Without `0051` the replays of `challenge`, `scheduler`, `codec` and `traced` leave their
recordings, and without `0053` the one of `loaders` is refused, the inputs of
`challenge`, `motion` and `probe` are not held, and a build with V8's debug checks
crashes on `traced` as it records. With v0.6.1 these of the first 28
fail, by what its recorder leaves out:

| Page | With v0.6.1 |
| --- | --- |
| `canvas-pixels` | `left`, complete and light: the stream lacks the `data` of an `ImageData` |
| `frozen` | complete: `left`; light: `matched_incomplete`. The stream does not say that an array was frozen |
| `wasm-async` | inputs not held, complete and light: the `stack` of an error, and in a light one also which module a promise gave |
| `streaming-wasm` | light: inputs not held, for the same module |

In a light recording of v0.6.1, `matched_incomplete` with `whether an array of the
browser was frozen` is also right for any other page that got an array from the
browser. The command counts it as failed, so with that browser 25 of the first 28
pages pass complete and 14 pass light.

The time column is the page's own clock from its script's start to its answer. The
pages are small, so read the ratio as a rough size of the slowdown, not a
benchmark. The rest of this page is the longer check by hand, for what the command
does not look at: a second tab, a reload, clearing, and what to send when
something fails.

## Before you start

- A Brave Browser Development built from this checkout with the recording
  patches applied: V8 `0028` (the stream writer; `0029` to `0031` add what each
  kind of record holds) and Chromium `0072` (the transport)
  ([build path](integrated-brave-build.md), [paired release](paired-release.md)).
  The launcher looks for the switch name `reb-recorder-socket` in the browser
  code and `reb_recording` in the V8 flag table, and refuses to start without
  them, naming the file. That refusal is the first check, not a failure of the
  build: an older Brave must be refused.
- `make live`, the app, and `reb-api` all use the recorder and verifier that
  belong with them: `build/` for `make live`, the app bundle
  (`Origin Trace.app/Contents/MacOS/OriginTraceRecorder` and
  `OriginTraceRecordingVerify`) for the app and for `start_live_session`.
  `make app-build` builds both.
- An owned page that exercises what the recording must keep: a script, a Wasm
  module, a Worker, a `fetch`, a second tab. For example a folder with an
  `index.html` that loads those, served on loopback:

```sh
cd "$PAGE_DIRECTORY"
python3 - <<'PY'
import http.server, socketserver
class Handler(http.server.SimpleHTTPRequestHandler):
    # Reverse DNS of the client can stall the answer for half a minute.
    def address_string(self): return self.client_address[0]
socketserver.TCPServer.allow_reuse_address = True
socketserver.TCPServer(("127.0.0.1", 8765), Handler).serve_forever()
PY
```

## Start

Any one of these starts the same session. The mode is off unless you name it,
and it is never read from a saved preference.

```sh
# 1. make live
export REB_BRAVE_BINARY="/path/to/Brave Browser Development.app/Contents/MacOS/Brave Browser Development"
export REB_LIVE_SESSION_ROOT="$HOME/reb-recording-check"     # the folder the session is kept in
REB_COMPLETE_RECORDING=1 make live
```

2. The app: Start panel, choose **Content capture**, open **Advanced options**,
   tick **Complete recording (experiment)**, start. The option needs Content
   capture because the recording keeps request content.
3. An agent or the command line (needs `--confirm-sensitive-capture`):

```sh
reb-api session start --url http://127.0.0.1:8765/ --localhost-only \
  --confirm-sensitive-capture --complete-recording \
  --brave-binary "$REB_BRAVE_BINARY" --sessions-root "$HOME/reb-recording-check" > session.json
# or, over MCP, with --allow-effects --allow-session-start:
#   start_live_session {"url": "http://127.0.0.1:8765/", "complete_recording": true}
```

Open the page, use it for a minute (load it, run what it runs, open a second
tab, reload), then end the session by closing Brave, or `session_action`
`end`, or `Ctrl-C` for `make live`. Keep the session folder: it is
`$REB_LIVE_SESSION_ROOT/<session id>/` (the launcher prints it as the session
directory).

## What to look at while it runs

| Where | What it should show |
| --- | --- |
| launcher output | `Recording files: every page thread's execution is stored in <session>/recording ...` |
| app title bar, `get_session_context` | **Complete recording**; `capture_options.complete_recording: true` |
| `<session>/recorder.log` | the recorder's own lines, no line that says it failed |
| `<session>/recording/manifest.json` | rewritten about every 2 seconds: `closed: false`, streams `state: "writing"` with `words` growing |
| `<session>/recording/streams/` | one folder per page thread (main thread and each worker), `*.rebr` chunks of up to 16 MiB |

```sh
SESSION="$REB_LIVE_SESSION_ROOT/<session id>"
python3 - "$SESSION/recording/manifest.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
print("closed:", m["closed"], " incomplete:", m["incomplete"])
for s in m["streams"]:
    print(s["stream"], "kind", s["thread_kind"], "process", s["process_id"], s["state"], s["words"], "words")
PY
```

`thread_kind` 1 is a main thread, 2 a dedicated worker, 3 a shared worker, 4 a
service worker, 5 a worklet and 6 an audio worklet. Each renderer you opened must
have a stream of kind 1, and every Worker you started one of its own. A page thread that finds no ring leaves the
named gap `recording_rings_unavailable` in the event stream and a reason
in `incomplete`; either is a finding, not noise.

## What `complete` must say

When the session ends the launcher prints one line and writes the report:

```text
Recording COMPLETE (conditions 1 to 4 hold; condition 5, the decoder, was not run); N of N streams are whole. Report: <session>/recording-verification.txt
```

That is the pass, with all of these true:

1. **The line says `COMPLETE` and `N of N`**, with N at least the number of
   renderer main threads you opened (one per tab, plus workers). `NOT COMPLETE`
   or `M of N` with M below N is a finding: send the report. **`Recording EMPTY
   (0 of 0 streams are whole)` is not a pass**: no page thread reached the
   recorder, so the browser's relay or the sink did not start.
2. **`recording-verification.json` agrees**:

```sh
python3 - "$SESSION/recording-verification.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
assert r["complete"] is True and r["closed"] is True and r["manifest_readable"] is True
assert r["incomplete"] == [] and r["unlisted_streams"] == []
assert r["whole_streams"] == len(r["streams"]) >= 1
assert all(s["whole"] and not s["failures"] for s in r["streams"])
print("complete:", r["whole_streams"], "streams")
PY
```

3. **Every stream ended cleanly**: `state` is `ended` or `producer_gone` in the
   manifest, never `gave_up`, `disk_full`, `lost` or `writing`, and
   `discarded_words` is 0.
4. **The recorder closed it**: the launcher printed no `forcing the recorder to
   stop` and no `the recorder ended with status`, and `recorder.log` ends
   without an error.
5. **No thread went unserved**: `get_session_summary` lists no
   `recording_rings_unavailable` gap, and the manifest's `incomplete` is empty
   (a thread that found no free ring is named there).
6. **The page stayed usable**: it kept loading and answering during the
   session, only slower. A tab that hangs or a gap that says a thread gave up
   (`gave_up`) is a finding about the waiting rule, whatever else is true.

`get_session_completeness` reads this same report, so it is a second check of the pass:
the answer's `recording.state` is `judged` and `recording.complete` is true, there is
no `recording_incomplete` cause, and its qualifier says the decoder was not run. A
`recording_incomplete` cause lists the verifier's own reasons and any
`recording_rings_unavailable`, `recording_ring_limit_reached` or
`recording_process_without_probe` events the browser wrote; while the session runs the
cause is `recording_not_judged_yet`, which is no finding.

The verifier checks conditions 1 to 4 of "Complete" in the contract. Condition 5,
that the decoder consumes every word and finds every function, module and blob,
is not checked and the report says so; `complete` is never a claim that
everything decodes.

Check it again at any time, by hand or after copying the folder:

```sh
build/reb-recording-verify "$SESSION/recording"               # text, exit 0 only if complete
build/reb-recording-verify --json "$SESSION/recording"
```

## The light recording

`REB_LIGHT_RECORDING=1 make live`, `--light-recording` or
`{"light_recording": true}` starts the other mode on the same browser, which must
also carry V8 patch `0038`; the launcher refuses one whose V8 has no
`reb_recording_inputs`. Repeat the check above on the same page with these
differences:

- the title bar shows **Light recording**, and `capture_options.light_recording` is
  true;
- the last line reads `INPUTS ONLY, STEPS NOT RECORDED`, the report has
  `inputs_only: true`, `complete: false`, no `incomplete` reason, and every stream has
  `light: true` and an empty `not_held`; the verifier's exit status is 3.
  `COMPLETE` is a finding here. A stream with a value that was not kept reads
  `NOT every input held`, with what and where, and the exit status is 1. The
  `wasm-vm` page below is one in a browser without V8 patch `0044` (v0.6.1): the
  browser settles the promise of an asynchronous compile with a
  `WebAssembly.Module` or `Instance`, and that V8 cannot say which
  (`content_not_described` in `host_entity`). With the patch the page must hold
  every input;
- in a browser with `0044`, also record owned pages that do these, each of which
  must read `inputs_complete`: `WebAssembly.compile` and `instantiate` of fetched
  bytes, `compileStreaming` and `instantiateStreaming`, a compile of bad bytes and
  of a failed fetch, and a module the page posts to a worker, whose own stream the
  same holds for. `xxd -s 64 -l 8` of a stream's `0.rebr` starts with `03`, the
  version;
- `list_recording_streams` answers `inputs_complete`, or names the first value
  that was not kept, and `get_recording_steps` answers 409;
- `get_session_completeness` answers `complete_with_named_exclusions` at best;
- the page should feel close to normal. Time the same action with and without the
  recording, note the size of `recording/`, and report both: the numbers in the
  contract come from V8's own test build, with no page, no DOM and no recorder;
- a `reb-replay` with V8 patch `0045` [plays it](../product/replay-tool-v1.md#a-light-recording).
  The steps below are the same, and so is the command of
  [the Wasm VM page](#the-wasm-vm-page), with `--light` added. In `replay.json`,
  `compares` reads `inputs and call places`, and `light` has the counts.

## Replay it

The [replay tool](../product/replay-tool-v1.md) runs the recorded code of one
thread again, offline, and says whether it was the same run. It has replayed the
owned pages above and no page of a real site, so on another page an answer other than
`matched` may be a gap in the tool. Use owned pages and nothing else.

Build the program from the sources of the browser that recorded. Do it in a
copy-on-write clone of the browser worktree, so the checkout with the working
browser is not touched. These steps were run on 2026-12-22 and took 12 minutes. CI
compiles the program with a standalone V8 on Linux only (x64, and arm64 in the
simulator), without V8's debug checks, which this build has on.

```sh
REPO=/absolute/path/to/this/repository
WT=/absolute/path/to/the/browser/worktree     # holds src/; no build running in it
SIDE="$WT-replay"                             # same APFS volume
BROWSER_OUT=out/Static_arm64                  # the folder the browser was built in
cp -c -R "$WT" "$SIDE"
find "$SIDE" -type l -lname "$WT/*"           # must print nothing: such a link leads back
# After a component build it prints three cxx.h links below the browser's own output
# folder. Point them into $SIDE; the replay build does not read them.
ls "$SIDE/src/v8/src/reb-replay"               # the sync applied 0039 with the other patches
mkdir "$SIDE/src/out/Replay"
cp "$SIDE/src/$BROWSER_OUT/args.gn" "$SIDE/src/out/Replay/"
```

If that folder is missing or older than this checkout, sync the browser worktree
with this checkout before you clone it. **Build the program with the same patches
as the browser that recorded.** The program writes the recording again with its
own recorder and compares the two, so one with patch `0042` stops at word 47 on
every recording of a browser without it.

In
`out/Replay/args.gn`, keep every argument of the browser. Set only
`is_component_build=false` (a component build has no `reb-replay` target; change
the line, or add it) and, if a warning stops the build,
`treat_warnings_as_errors=false`. `target_cpu`, `is_debug`, `dcheck_always_on`,
`is_official_build` and every `v8_` argument decide what V8 is compiled, so they
must stay the browser's. Then:

```sh
export PATH="$SIDE/src/brave/vendor/depot_tools:$PATH" PYTHONPATH="$SIDE/src/brave/script"
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
cd "$SIDE/src" && ./buildtools/mac/gn gen out/Replay && autoninja -C out/Replay v8:reb-replay
```

Run it from that folder: V8's snapshot and ICU data lie beside it. A recording
of a browser without `0038` may be replayed by a program with it, since `0038`
leaves the full stream as it was (only the flag hash differs, which is reported
and not compared); the pair has not been tried.

Describe the global of the browser that recorded and replay the session. Every
stream is played, and each gets a line and a folder of its own. `--stream` plays one
alone (the manifest lists each stream's thread and size), and a page with workers
needs `--worker-global` as well, once for each kind of worker:

```sh
cd "$REPO"
node tools/global-shape/collect.mjs --browser "$REB_BRAVE_BINARY" --out "$HOME/reb-shape" --constants
python3 tools/replay-recording.py --session "$SESSION" \
  --program "$SIDE/src/out/Replay/reb-replay" \
  --global "$HOME/reb-shape/bare.json" --confirm-offline-execution
```

Write down, from the `replay.json` in the folder of the page's main thread:

1. `verdict` and `ended_by`. A browser that is closed with its page ends the
   main stream with its process (`process_exit`), and a whole one can be
   `matched`, [by these rules](../product/replay-tool-v1.md#when-a-match-is-whole).
   With `matched_incomplete`, `recording_lacks` says why. With `left` or `refused`, note the `why`, `word` and `place`. That
   sentence is the finding: it names the first thing a real page needs that the
   tool lacks. How far it came is `compared_words` of `recording.words`.
2. `flag_hash`: the two differ in a replay that matched too, because the program
   sets V8 switches of its own, and a browser that records light has others than one
   that records everything. So a difference alone says nothing. When a replay `left`
   and one of the browser's V8 flags would explain the place, pass that flag with
   `--v8-flags` and play it again.
3. `sources`: the two are the same when the program was built with the browser. If they
   are not, build the program again before you look into a replay that `left` or was
   `refused`, also when the last build said it was done: a target that failed leaves the
   program of the build before.
4. `global.problems` and `callbacks_with_more_than_one_function`.
5. The same page with its script reduced to one line. If that is refused too, the
   cause is the global or the start of the page and not the program.

### The Wasm VM page

`wasm-vm` is the page that depended on how the program was built. A recording of
a browser without patch `0042` holds a V8 type number for a Module and an
Instance, and V8's build arguments decide those numbers. The standalone V8 this
program was written against numbers them 8 lower than Brave, so it refuses such a
recording by that reason. `0042` records them by module and instance number
instead, and a program built in the browser's tree replays such a recording.

With a browser that has `0042`, build `reb-replay` as above, dump the global as
above, then record and replay the one page:

```sh
cd "$REPO"
make broker artifact-receiver recorder recording-verify decoder origin-trace-backend
python3 tools/first-real-recording.py --brave-binary "$REB_BRAVE_BINARY" --case wasm-vm \
  --replay-program "$SIDE/src/out/Replay/reb-replay" \
  --replay-global "$HOME/reb-shape/bare.json"
```

The case passes when every replay matched. Any refusal or `left` is a new finding;
send the `replay.json`.

## Clearing a session

`capture clear` (**Clear events** on the Fingerprinting screen, `capture_action` with
`clear`) removes the recording with the other session files. The answer says how
much went: `recording_removed: {"files": N, "bytes": M}`. It is refused, with
nothing removed and nothing else cleared, while a recorder still holds
`recording/recorder.lock` (the recorder lives until the session ends), and when
the folder or any file in it is a link, another user's or readable by others.
A session whose recording you no longer want after it ended is removed by
deleting its folder, which holds nothing but this user's files.

## If it does not pass

Send the end line, `recording-verification.txt`, `recorder.log`, and
`manifest.json` (its `streams[].state` and `incomplete` say which thread and why;
none of them contain page data, only counts and names). Do not send the chunk
files: they hold page source and request content.
