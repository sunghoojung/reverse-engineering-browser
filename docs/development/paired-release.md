# Origin Trace + Brave v0.6.2 paired release

A paired release publishes Origin Trace together with the exact Brave Browser
Development build it was accepted with. v0.6.2 pairs the app with a new browser
built locally from the same pinned sources as v0.6.0 and v0.6.1 in
[`browser/config/`](../../browser/config) (Brave `v1.99.57`, Chromium
`157.0.8103.79`, V8 15.7) and this repository's overlays and patches as they
are now. The browser inputs changed after the v0.6.1 build commit `bd3cd7ea`,
so the v0.6.1 build cannot be paired again; follow the
[runbook for v0.6.2](#build-runbook-for-v062). v0.6.0 was the first build from
these pins. v0.5.1 was the last browser from the earlier pins (Brave
`v1.95.52`, Chromium `151.0.7922.108`), and v0.5.2 paired it again unchanged;
see [Reuse an unchanged browser](#reuse-an-unchanged-browser). The historical
companion-only path is recorded in [companion-release.md](companion-release.md).

The browser is not built in clean CI: the
[standard hosted runner lacks the disk](brave-distribution.md#release-gate).
The release discloses that it is a local workstation build, ad-hoc signed, not
notarized and not an official Brave release. CI fetches it from a pinned URL and
checks it against pinned SHA-256 digests, the browser-input equivalence of the
build commit and the CDHash its provenance records before anything is published.

## Build runbook for v0.6.2

Each compile attempt costs hours, so the steps run in fail-fast order. The
examples use `REPO` for a clean clone of this repository, `WT` for the new Brave
workspace, and `OLD_REPO` and `OLD_WT` for the clone and the workspace that built
v0.6.1. The path of `WT` is as long as the one of `OLD_WT`, which the carry of
[step 5](#5-build-the-candidate-from-a-guarded-checkout) needs:

```sh
REPO=/absolute/path/to/reb-v062
WT=/absolute/path/to/reb-brave-157-v062
OLD_REPO=/absolute/path/to/reb-v061
OLD_WT=/absolute/path/to/reb-brave-157-v061
BRAVE="$WT/src/out/Component_arm64/Brave Browser Development.app/Contents/MacOS/Brave Browser Development"
REB_API="$REPO/apps/origin-trace-backend/target/debug/reb-api"
```

### What changed since the v0.6.1 build

The pins did not change, so everything the earlier builds proved about them
still holds: depot_tools, Brave's own patches, the toolchain and the `gn gen` of
the overlay targets. Compared with `bd3cd7ea0ade312cd32b87a09cd9d34c6d689446`, no
existing patch changed, and every new one comes after the last of its stack. The
stacks now hold 34 Brave, 72 Chromium and 57 V8 patches:

- Brave `0029` to `0033`: what Shields injected and refused, WebSockets it
  refused, the capture ended before the page processes are, a redirect that is
  not followed, and a stopped page let go before another one takes its place.
- Chromium `0076` to `0084`: runtime buffers bounded by their bytes, WebSocket
  handshakes, frames and starts, CORS preflights, what a service worker answered,
  requests the page's policy or the network stack refuses, who asked for a load
  the browser starts later, and the two notices at the end of a page: before its
  process ends, and while the debugger holds it.
- V8 `0043` to `0056`: modules named in light recordings, light recordings
  replayed, what pages of real sites do recorded and replayed, armed sites
  reported when a configuration arrives, everything a dispatcher reaches
  followed, DOM calls recorded at one cost, the last sampling window counted,
  the pausing debugger's reads, and the digest of the recorder's sources. `0043`
  adds only a test.
- Overlay changes to nearly every sink, the transport, the host, the recording
  relay, the Console and the pausing debugger. New overlay files hold the
  WebSocket capture, service worker answers, refused requests and preflights,
  Console commands that wait, debugger values and replies, counts held for a full
  queue and the wait before a page process ends.
- `native_artifact_body_tee.cc` and `.h` moved from the overlay's `browser/`
  folder to `common/`. They are the only files of the v0.6.1 overlay that are gone,
  and the carry deletes the old ones from its copy.

A patch that a released browser was built with is never edited again, because a
carried checkout already holds it. That is every one the v0.6.1 build had: Brave
to `0028`, Chromium to `0075` and V8 to `0042`. Once this browser is built, the
new ones join them. A later fix is a new patch at the end of its stack.

The last commits of these inputs were compiled on 2026-12-23 as component builds
in a development checkout of the same pins, with debug checks on. A development
checkout is not in a recorded state, so its browser is never the candidate.

The distribution build differs from that component build in one argument that
matters here: `build-brave-distribution.sh` passes `dcheck_always_on:false`, so
the distributed browser has no Chromium or V8 debug checks. Code that is only
used in a check must still compile without it. CI compiles the V8 patches both
ways. The Brave and Chromium patches and the overlay are compiled without debug
checks only here, and the first such build finds nothing in a compiler cache
filled by earlier ones.

### 1. Fetch the build commit

Build from the `main` commit that merges the last compile fix, or from the
`main` commit after this release preparation if no fix is needed. That commit
becomes `build_source`. The release refuses the pair if any browser input
differs between it and the released commit, so merge nothing that touches them
until the pin PR in step 8 is merged. The browser inputs are exactly what the
Brave build reads, listed in `browser_inputs` in `prepare-release-brave.sh`:
`browser` (pins, overlays and patches), the six Brave scripts and the four
checkout helpers they import (`tools/brave_carry.py`, `tools/brave_patch_advance.py`,
`tools/brave_patch_contract.py` and `tools/check-integrated-brave-state.py`).
`include`, `src`, `protocol`, `services` and the app are not inputs: no overlay
source or GN target reads them. `make check` compiles the overlay sources
against `include` and `src` to keep the browser and its consumers compatible.

```sh
git clone https://github.com/sunghoojung/reverse-engineering-browser.git "$REPO"
cd "$REPO"
git checkout --detach <full build commit>
git status --short    # prints nothing
```

### 2. Preflight, in minutes

First ask whether the finished v0.6.1 build can be carried forward. The dry run
copies nothing, names the first change it cannot follow, and prints the disk the
build needs:

```sh
python3 tools/check-integrated-brave-state.py carry --dry-run \
  --repository "$PWD" --brave "$WT/src/brave" \
  --receipt "$PWD/build/integrated-brave-state.json" \
  --previous-repository "$OLD_REPO" \
  --previous-receipt "$OLD_REPO/build/integrated-brave-state.json"
```

By its sources this release can be carried. A change that cannot be followed
([the list](integrated-brave-build.md#carrying-a-finished-build-forward)) is settled
in the browser inputs before the build commit of step 1 is chosen, or the candidate
needs a fresh `--init`, with its disk and hours.

```sh
uname -m                                          # arm64
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer xcodebuild -license check
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer xcrun --sdk macosx --show-sdk-version
node --version                                    # v24.16.0 or later on the 24 line
corepack pnpm --version                           # 11.11.0 or later
command -v pnpm sccache cargo python3 zstd
df -h "$(dirname "$WT")"                          # what the dry run asks for; 150 GiB for a fresh --init
make lint check e2e sanitize                      # this checkout is the one CI saw
```

A fresh `--init` also runs Brave's DEPS hooks, which take the first `pnpm` on
`PATH`, and `brave/vendor/web-discovery-project` pins pnpm 11.25.0, so a
fixed-version pnpm from Nix or Homebrew stops that hook. The v0.6.0 and v0.6.1
builds put a Corepack shim first on `PATH`, which follows each project's
`packageManager` pin:

```sh
corepack enable --install-directory "$PWD/build/corepack-shims" pnpm
export PATH="$PWD/build/corepack-shims:$PATH" COREPACK_ENABLE_DOWNLOAD_PROMPT=0
```

### 3. Find compile errors in a development checkout

A browser input that changes after the last compiled commit is compiled first in a
development checkout, long before the candidate would reach it. Use a clone of a
checkout from the same pins, for example `OLD_WT` (`cp -Rc` on APFS copies nothing
until a file changes), and keep `OLD_WT` itself as it is: the carry reads it. The
clone is not guarded and never becomes the candidate. Work from a second worktree
of this repository at the build commit:

```sh
git -C "$REPO" worktree add "$REPO-dev" <build commit>
cd "$REPO-dev"
export REB_BRAVE_DIRECTORY=/absolute/path/to/the/clone/src/brave
make browser-sync                    # overlay, then the three stacks
make brave-probe-check               # gn gen, then every integration object only
./scripts/brave-toolchain.sh build   # incremental full browser
./scripts/build-brave-distribution.sh   # the same inputs without debug checks
```

The sync never reverses a patch and refuses a stack that is not an applied
prefix, so a new patch always comes after the last one of its stack.

### 4. Fixing a compile error

Fix it on a branch from the build commit with nothing else in it, iterate in
`$REPO-dev` until both builds pass, run the repository gate and merge the fix. An
overlay file is changed in place. A patch that no released browser was built with
(see [What changed](#what-changed-since-the-v061-build)) may be corrected, and then
that stack's patches are reversed in the clone from that one on, newest first, as
[Fixing a compile error](integrated-brave-build.md#fixing-a-compile-error)
describes. Any other patch keeps its bytes, and the fix is a new one at the end of
the stack. Each merged fix moves the build commit of step 1 to that merge.

### 5. Build the candidate from a guarded checkout

The development checkout is no longer in a recorded state, so it is never the
candidate. **Carry the v0.6.1 build forward** once the dry run of step 2 accepts
the build commit. This compiles only what changed:

```sh
cd "$REPO"
export REB_BRAVE_WORKTREE="$WT"    # does not exist yet; its path is as long as OLD_WT's
REB_BRAVE_JOBS=<cores> ./scripts/build-integrated-brave.sh --carry "$OLD_REPO"
```

It refuses every change it cannot follow and says what to do. The
[guide](integrated-brave-build.md#carrying-a-finished-build-forward) lists the
refusals and what it does with the disk. Keep the previous workspace and its
source checkout; the copy never writes to them.

**A fresh `--init`** is required for new pins, a changed or removed old patch, a
removed overlay file that something is generated from, or when there is no finished
build with both receipts:

```sh
cd "$REPO"
export REB_BRAVE_WORKTREE="$WT"
REB_BRAVE_JOBS=<cores> ./scripts/build-integrated-brave.sh --init
```

An interrupted run resumes when you repeat the same command. The wrapper stops
at the first failure, in this order: the disk reserve, pin and clean-tree
checks; the copy, or Brave's download and init; `make brave-doctor`; the sync of the
overlay and the three stacks; the repository-only native checks; Brave's
`--prepare_only` and policy templates (the first `gn gen`); the service flag
check on `args.gn`; `make brave-foundation-check` (every integration object,
then the proxy adapter tests); the full component browser build; and
`make app-build native-console-check` with the companion signature. A failure
after step 3 passed points at a difference between the two checkouts, not at the
new inputs.

### 6. Focused gates on the built browser

```sh
REB_BRAVE_DIRECTORY="$WT/src/brave" make brave-probe-check
python3 tools/check-brave-services.py --args "$WT/src/out/Component_arm64/args.gn"
python3 tools/check-brave-services.py --brave "$WT/src/brave" --gn "$WT/src/buildtools/mac/gn"
make native-console-build
python3 tools/check-native-console.py --binary build/reb-console --browser "$BRAVE"
REB_BRAVE_BINARY="$BRAVE" make compiled-script-capture-check
```

`check-native-console.py --browser` is the native Console runtime gate: a
disposable profile, a local fixture, Blink and V8 execution, timeout recovery,
preview and Unicode limits and teardown. `compiled-script-capture-check` drives
every way a script reaches V8 through a real session and compares the stored
sources (#446, #450). It reads version 3 `script_compiled` records (#633): a
syntax error and a blocked `eval` and `new Function` carry their outcome, and
inline, fetched and timer string scripts their origin.

### 7. Live acceptance

Every case runs on a page you own in a visibly labeled session, per
[SAFETY.md](../../SAFETY.md): an owned loopback fixture, never a public site.
Nothing is taken over from the v0.6.1 acceptance or from the development builds:
each claim in `PENDING_LIVE` in
[`write-release-pair.py`](../../tools/write-release-pair.py) names the check that
has to prove it on this build, and all of them are in this step, step 6 or
[the replay program](#the-replay-program). Keep the evidence of each run.

**What runs by itself.** `REB_BRAVE_BINARY="$BRAVE" make live-acceptance-check`
serves the fixtures in `tools/live_acceptance/` and runs its 15 named sessions
in fresh profiles, and prints PASS, FAIL, SKIP or the exact MANUAL steps per case.
The [tools README](../../tools/README.md#live-acceptance) lists what each
session covers. Run its MANUAL steps by hand.

**What replays a recording waits for step 8.** `reb-replay` has to be built with the
arguments of the browser that recorded, and a component build has no such target. So
the rows below that name `reb-replay` or `--values` run on the extracted ZIP of step
8, with the packed program and the dumps beside it:

```sh
# $check and the packed program come from section 2 below.
BRAVE="$check/Brave Browser Development.app/Contents/MacOS/Brave Browser Development"
R="$check/packed/reb-replay"
replay=(--brave-binary "$BRAVE" --replay-program "$R/reb-replay" --replay-global "$R/window.json")
for kind in worker shared-worker service-worker audio-worklet; do
  replay+=(--replay-worker-global "$R/$kind.json")
done
for mode in "" --light; do
  python3 tools/first-real-recording.py "${replay[@]}" $mode                 # the seven pages
  python3 tools/first-real-recording.py "${replay[@]}" $mode --site-shapes   # the 124 site shapes
done
```

**A session of your own.** The content start, for the rows below that need one, is:

```sh
"$REB_API" session start \
  --url http://127.0.0.1:<port>/ --localhost-only --fresh-profile \
  --request-content --confirm-sensitive-capture --canvas-images \
  --request-stacks --promise-stacks --document-start --wasm-dispatch --wasm-call-indirect \
  --brave-binary "$BRAVE" --sessions-root "$(mktemp -d)" \
  --duration-seconds 3600 > session.json
EP="$(python3 -c 'import json; print(json.load(open("session.json"))["endpoint_file"])')"
"$REB_API" call get_session_summary --read-only --endpoint-file "$EP"
"$REB_API" call get_session_completeness --read-only --endpoint-file "$EP"
```

Open each page with `session_action` (`open_url`), read the evidence with
`get_session_summary`, `get_session_completeness`, `get_events` and the
recording reads, or connect an agent with
`scripts/reb-api-mcp.sh --endpoint-file "$EP" --permission full` (see the
[agent cookbook](agent-cookbook.md)), and end the session with
`session_action` (`end`, `confirm`).

**What the browser PRs since v0.6.0 asked for.** The rows whose session is a name
in code form at the start are cases of `make live-acceptance-check`, and
`LIVE_ACCEPTANCE_SESSION=<name>` runs that session alone. A row that begins with
**By hand** is not, and neither is one that names no such session.

| Session | Check | From |
| --- | --- | --- |
| The extracted ZIP of step 8 | Baseline: a fresh session records Wasm `br_table` and `call_indirect`, the Canvas readback image, network and fingerprint surfaces, and the native Console runtime gate passes | release notes |
| Complete recording and replay | The [complete recording live check](complete-recording-live-check.md): `python3 tools/first-real-recording.py` with `reb-replay` records and replays its seven owned pages (plain, JavaScript VM, Wasm VM, DOM, `fetch`, Worker, iframe), every stream whole and `matched`, and once more with `--light`, every input held and `matched`. Then `recorded`, that guide's session with a second tab: the end line `Recording COMPLETE` with every stream whole, a kind 1 stream for each renderer and one for each Worker, every stream `ended` or `producer_gone` with no discarded word, no `recording_rings_unavailable` gap, `get_session_completeness` judging the recording complete, and a page that stays usable. An older Brave, such as v0.6.0's, must be refused at the start | #627, #628, #630, #636, #639, #643, #645, #646, #676, #686, #692, #702, #703 |
| `recorded` | `list_recording_streams` reads `complete` with every stream whole and its JavaScript and Wasm coverage bits set; `get_recording_functions` lists the page's JavaScript and Wasm functions with branch counts; `locate_recording_event` finds the page's `fetch` event in its stream; the outside input records are counted, with no kind the reader does not decode. | #632, #634, #635, #637 |
| `ends`: content sessions ended by quitting Brave, with Ctrl-C in the launcher's terminal and with SIGTERM | A `capture_stream_end` record (`get_events` with that type) for the browser stream and every page process; the browser's log says that it delivered its queue to the broker (`REB_TRANSPORT_FLUSH`); `get_session_completeness` names no `browser_end_missing` and no `burned_numbers_unverified`. All nine `document.cookie` reads of the page are counted ([the last counts](../../protocol/native-stream-end-v1.md#the-last-counts)) | #629, #631, #694, #702, Brave `0025`, `0028` and `0031`, Chromium `0082` |
| `ends`: one with a short `--duration-seconds`, Brave left running, one whose page is in a closed tab, one whose page went to another site, and one with a page process killed with SIGKILL | Every stream ends with a `session_expired` end record before the broker stops. The process of the closed tab and of the page that was left, which stays in the back/forward cache for about 20 s first, ends with reason `process_exit` and all nine reads counted. The killed one ends with `process_exit`, its counts, eight reads and one `native_script_cookie_reads_unwritten` gap, which the verdict names as its only loss. The closed tab needs the Accessibility permission, else it is `SKIP` | #629, #694, Chromium `0082` |
| `exchanges`: a page that fetches from another origin with a custom header, one the server allows, one it refuses, one it redirects, the first again within its `Access-Control-Max-Age`, and one from a shared worker | Each preflight sent is a Traffic row with method `OPTIONS`, initiator Preflight, both `network` header blocks, its status, and the request it was sent for in Initiator; the redirected one has the server's 302 and failed with -303 (`ERR_INVALID_REDIRECT`), with an `unfollowed_redirect`; the repeat has none. `get_session_summary` counts one `cors_preflight` exclusion, the shared worker's | #777 |
| `exchanges`: a page whose service worker answers from a string, a Blob, a stream and a script it makes itself, and passes one request on | Each answer is on the page's own Traffic row with its status, the headers the worker set and the bytes the page read, and the script's text is in Sources; the server saw none of the made ones. `get_session_completeness` has no `worker_answers_not_recorded` cause. A `new Response(new Blob())` and a stream take different paths through Chromium patch `0080` | #777 |
| `exchanges`: a page whose script asks for an image three ways, an `EventSource`, a video and a `fetch`, and whose markup, style sheet and module `import` each ask for one more | Each of the script's loads has initiator Script, and its Initiator tab names the line that asked, though the browser started all but the `fetch` later; the others read Parser, CSS and Module import. None that a script asked for reads Parser | #777 |
| `exchanges`: a page with an inline SVG image and an iframe, each a `data:` URL longer than 116 bytes, and whose script fetches another it made | The Response tab of the iframe's row shows its HTML, stored whole. `get_session_completeness` has one `long_data_urls` exclusion that counts both, one unproven `script_data_urls` cause for the third, and no `request_content_not_retained` cause | #777 |
| `exchanges`: a page that asks another site for JSON with `fetch(url, {mode: "no-cors"})`, once with a `Content-Length`, once chunked and once with status 404, once with `HEAD`, and once as an image | The `HEAD` answer reads "Empty body": it has none to withhold. Each other row says that the browser blocked the body (ORB), with the size the server announced or that it announced none, its size cells are unknown and not 0, and its Headers tab has what the server sent. The image failed with -32 (`ERR_BLOCKED_BY_ORB`) | #777 |
| `exchanges`: a page whose Content Security Policy forbids an image, a script, a `fetch`, a beacon, a video, a `<track>` and an `<object>` of another site, a worker, a shared worker and a service worker of its own, and whose worker is forbidden an `importScripts`; that asks the other site with `mode: "same-origin"` and for a worker script, and its own with a password in the URL | Each has one Traffic row, status Blocked with the reason (`csp`; `same_origin_mode` twice; `url_credentials`), the code that asked in Initiator (Parser for the image; not judged for the `<object>`, which layout asks for), and the server saw none | #777 |
| `metadata`: a page that sends a `PUT` to another site in a session without request content | `get_session_summary` counts one `cors_preflight` exclusion, for the one `OPTIONS` the server saw. Chromium reports none there, so a count of 0 means that the sink's own rule did not run | #777 |
| `exchanges`: the shared worker's `fetch` of the first page | Its row is marked Headers lost, and says that no record of its request headers and cookies arrived. The requests the page itself sent to the other origin are not marked. The provenance of any cookie name says that not every cookie list was recorded | #777 |
| `records` | 15 POSTs with bodies leave no sequence gap in `get_session_summary` | #622 |
| `records` | A page that grows its Wasm memory in its first task stores one final snapshot; the replaced views are named `runtime_buffer_wasm_memory_grown`, and `runtime_buffer_checkpoint_limit` is absent. An `ArrayBuffer` transferred to a worker in the task that made it is `runtime_buffer_detached` | #622 |
| `records` | One script that makes the same buffer contents several times in a task stores one snapshot; a script named only by a `sourceURL` label keeps its buffers under its script ID and the label is not stored | #626 |
| `records` | A Wasm loop in one endless task delivers its records while the task runs; ending its process in the middle of the task keeps every record already sent, with its document and tab | #626 |
| `records`: default Wasm sampling on a page that loads more modules in one task than the 256 MiB credit holds, then runs a hot loop through them | At most one `_module_backlog` named gap of each form per sample window, no `native_wasm_module_backlog`, and no hole in the session's numbers | #572 (#561) |
| `records` | Invalid Wasm bytes, `WebAssembly.validate` and a second load of a module already loaded each leave a `wasm_module` record with the bytes and the outcome; the invalid bytes keep V8's error text | #633 |
| `workers`: `REB_NATIVE_JS_DISPATCH_SITES` naming the workers' own interpreters, armed from a first session | A dedicated worker by URL, blob, data URL and module, a nested one, a script it loads with `importScripts`, a shared and a service worker and a paint and audio worklet each write `js_dispatch_observation` records with their realm, their own `frame_id` and the right owner; two workers of one script count ordinals from 0 apart; a worker ended with `terminate()` in its loop leaves the others recording; the launch line says `js_dispatch_workers=on` | #674 |
| `REB_NATIVE_JS_DISPATCH_SITES` naming a site that a service worker's script runs once at top level, compiling nothing afterwards, with the worker started in a renderer of its own | Not a claim yet: the site either records or writes the `compiled_before_arming` gap, which tells whether the script or the configuration came first ([#681](https://github.com/sunghoojung/reverse-engineering-browser/issues/681)). Neither one is a fault | #681 |
| A function saved in Origin Trace for call recording while a page that compiled it at load sits idle | Within a second of saving, and with no click, call or compile in the page, `get_events` has one `native_js_invocation_site_<n>_compiled_before_arming` gap for its slot. Before V8 patch `0047` it came only when the page next compiled something or called an armed function. The same patch reports dispatch sites when a late configuration arrives; the service worker row above is where a live session can show that | #681, V8 `0047` |
| A complete and a light recording of an owned page that keeps `error.stack` of `document.createElement('')`, and whose worker posts it `/a(?<n>b)/.exec('xab')` and an array with a named property | The stream holds every input (`list_recording_streams` answers `held` for its `inputs`, and `own_properties_not_kept` is 0). `reb-replay` of both ends in `matched`, with the page's `stack`, `index`, `input` and `groups.n` in its answers. The v0.6.1 browser recorded the array with flag bit 5 alone and nothing of the `stack` | #743, V8 `0051` |
| A complete and a light recording of an owned page that logs its own state at a `switch` after an `await`, in a script compiled twice by `eval`, at the top of a script, in a class with a private field, and in WebAssembly with globals | `tools/replay-recording.py --values` with a recipe that names that state prints one verdict with the recipe and without. Every line of `values.jsonl` is JSON, says `"agreed": true`, and holds what the page logged, and the printed lines name both copies. With the `reb-replay` of v0.6.1 the complete recording is `left` at the `await`, and the second copy is missing | the live replay test, V8 `0052` |
| The [site shapes](complete-recording-live-check.md#the-site-shapes), complete and light, with this build's own `reb-replay` and fresh dumps of the page and of every kind of worker | Every page is `passed`. `scheduler`, `challenge`, `codec` and `traced` (the `stack` of a `DOMException`) and `loaders` (a module made of JSON) are the ones no browser without V8 `0051` and `0053` can record. In the recording of `probe`, which lists every name on `window`, `window.CSS` has a kind 15 `host_write` for `highlights` and no `not kept` cell of reason 4 | V8 `0053` |
| `accounts` | A page that times its own `br_table` loop for five seconds: a refused step costs a few nanoseconds, and each one-second window keeps its 64 records of that function. The session then reaches its time limit, a little longer than the loop, and is not ended by hand: the kept, identity and omitted counts add up to the steps the page made. A loop that runs into the last 250 ms before the limit has steps nobody counts ([the last window](../../protocol/native-wasm-dispatch-v1.md#the-last-window)). Compare with `--wasm-every-record`, where every step still costs a call | #657, #672, #675 |
| By hand: the page of `accounts` with a loop that ends by itself after two and a half seconds, stopped 200 ms later (Stop in the app, then the same with Ctrl-C in the launcher's terminal, and once more by closing its tab beside another one), before the page runs any more Wasm | The kept, identity and omitted counts add up to the steps the page made: the open window has its `wasm_dispatch_overflow` record with an omitted count, stored before the page process's stream end record. The browser before batch 7 has none for that window, which was 270 to 760 million steps, and nothing says so. Stopped again while the loop still runs: the counts are at most the steps the page had made and at least those it had told its server before the stop, `REB_TRANSPORT_FLUSH` is written, and the stop takes no longer than before by more than 250 ms. A page process that could not write them has one `native_vm_step_counts_unwritten` gap | #694 |
| An owned page with two functions named in a site file (`REB_NATIVE_JS_INVOCATION_SITES`): `f`, and a generator `g` that has not run yet. Only a site file can name `g`: the app and `js_invocation_site_action` refuse to save it (`unsupported_function`). One click starts a task 1.2 s later that calls `f` 200,000 times and ends with the first `g()`; the page is idle after it. Right after the click, hold the browser process, not the page's, with `kill -STOP` for 2.5 s and let it go with `kill -CONT`: else it empties the ring as fast as one task fills it, and nothing is refused. The session is stopped by hand a second and a half later, once paced and once with `--wasm-every-record`; a third one reaches its time limit | `get_session_summary` counts about 196,000 `queue_drops`, which shows that the ring was full; a run without them shows nothing. `get_events` has one `native_js_invocation_site_<n>_unsupported_function` gap for the slot of `g`, stored before the page process's stream end record, and no `native_gap_reasons_unwritten`. The browser before batch 7 has it in no record, because nothing in the page writes it after the click. No stop takes more than 250 ms longer than v0.6.1's ([the last counts](../../protocol/native-stream-end-v1.md#the-last-counts)). The dispatch sample count has no live check: nothing in the browser turns those samplers on | #694 |
| An owned page, in a session with content capture, that sets the cookie `reb=1`. One button reads `document.cookie` nine times in a loop, at one script position, and leaves the page idle. Two seconds later the session is stopped by hand (Stop in the app), and in sessions of their own with Ctrl-C in the launcher's terminal, with Quit in the browser's menu, by closing the page's tab beside another one, and by going to another site; a last one reaches its time limit | Each time `get_events` has five read records and five name records `reb` of type `script_cookie` for that position, each five with the counts 1, 1, 2, 4 and 1: nine reads. The last of each has the `thread_id` of the others and is stored before the page process's stream end record. The browser before batch 7 has four of each, eight reads, for every way but the time limit, and nothing says that one is missing. There is no `native_script_cookie_reads_unwritten` gap ([script cookie access](../../protocol/native-network-v3.md#script-cookie-access)). `ends` counts the nine reads for each of these ways | #694 |
| The same page with a button that reads `document.cookie` without a pause for five seconds and tells its server every so often how many it has made, stopped in the middle: by hand, with Ctrl-C, and by closing its tab | The counts of its read records add up to at least what the page had told before the stop, or the page process has one `native_script_cookie_reads_unwritten` gap. Both are right; fewer without that gap is not. The browser before batch 7 stops at a power of two without a word: 32,768 of at least 47,050. The stop takes no more than 250 ms longer than v0.6.1's | #694 |
| `REB_NATIVE_JS_DISPATCH_SITES` naming the interpreter loop of a script `run`, on an owned page that loads the script itself and in a same-origin iframe, keeps the iframe's `run` and removes the iframe. One click starts a task 1.2 s later that runs the page's own `run` for 200,000 steps and ends with one step of the kept `run`, whose document is gone; the page is idle after it. Right after the click the browser process is held for 2.5 s as in the row of `f` and `g`. The session is stopped by hand a second later; a second one reaches its time limit | `get_session_summary` counts about 192,000 `queue_drops`, which shows that the ring was full. `get_events` has one `native_js_dispatch_input_unavailable` gap with the `thread_id` of the page's `js_dispatch_observation` records and a time inside the click's task, stored before the page process's stream end record, and no `native_gap_reasons_unwritten`. The browser before batch 7 has it in no record after a stop by hand, because that thread meets no such step again | #694 |
| A content session with [filter lists](brave-filter-lists.md) `loaded` on an owned page that a list rule injects a script into and that asks for something a list refuses, with inline scripts, an `eval` and event handlers of its own. The same page without lists | What Shields ran is stored with the origin `shields_injected` and stands in Sources under **Added by Shields**, also Brave's own small wrappers of the session without lists. Every script of the page itself is not. The refused request ends in `request_failed` with `blocked_by_shields` and reads Blocked in Traffic | #731 (#663), Brave `0029` |
| A content session on an owned page that makes 2,000 small typed arrays with contents of their own in one task | Each content is stored once, `runtime_buffer_checkpoint_limit` is absent, and `get_session_completeness` names no buffer as lost. v0.6.1 kept 64 for a task | #717 (#701), Chromium `0076` |
| Twin runs | `python3 tools/check-twin-runs.py --only none,content,no-wasm,default --runs 5 --output DIR` on the owned page. Read the `default` row against `none` and `no-wasm` as [its README](../../tools/twin_runs/README.md#measured-on-the-v061-brave) says: `wasm` and `worker` under 2 ms (119 and 85 on v0.6.0), `calls` at most 10 ms above `no-wasm` (87 on v0.6.0), and the watchful page on its open path in every run | #654, #660, #661, #672 |
| `accounts`, a paced session with filled Wasm windows | The broker's stop record is `reb-broker-stop-v2` with `queue_drops` 0 and `named_gaps` above 0, and `get_session_summary` has a `named_gap` check and no `queue_drops` check | #660 |
| `pausing`: `LIVE_ACCEPTANCE_SESSION=pausing make live-acceptance-check`, a start with `--native-debugger`. This row and the other `pausing` ones below are its cases, about six minutes together | A conditional breakpoint, scopes, step and resume as the contract's [Live verification](../../protocol/native-debugger-pause-v1.md#live-verification) ran them on the v0.6.0 Brave. With a page and its busy same-process iframe, `pause` stops whichever of the two is selected, six times of six, and 16 times `step_into` stays in the page, past the end of its script. `get_events` with type `debugger_paused` reads each stop decoded, with reason `pause` and never `debugger_statement`, and its `stack_read` gives `get_request_stack` a recorded stack. There is one record for each of these stops and none of the other document. The browser before #778 never stopped the page, and the first build with it recorded more than 4,000 stops in the iframe for six pauses that never landed | #576, #625, #778, V8 `0055` |
| `pausing`: a page that goes while it is stopped, by its own reload, a link within its site and to another one, `about:blank`, its parent's reload, its frame's removal, the browser's reload and a closed tab. The last two need the Accessibility permission, else they are `SKIP` | The state then holds no document, `last_clear` is `navigated`, and the next page loads. `peer_lost` is a crashed page process, which is what the browser before #778 gives for every way but the removed frame. For all but that frame the page's beacons say what it still did, in this order: the rest of the task it was stopped in, `pagehide`, `visibilitychange` if it was visible, `unload`. The first browser of 2026-12-23 sent none of the last three for a closed tab and within its site ([What a stopped page still does](../../protocol/native-debugger-pause-v1.md#what-a-stopped-page-still-does)) | #778, #799, Brave `0033`, Chromium `0084` |
| By hand, in a session with `--native-debugger`: an owned page whose `pagehide` listener sends a beacon and holds a breakpoint, not stopped anywhere else, reloaded with the browser's button | It stops in the listener, and after `resume` the beacon arrives and the page loads again | #799 |
| By hand, in a session with `--native-debugger`: an owned page stopped at a breakpoint. `evaluate_on_frame` with `alert('held')`, and `get_native_debugger` while the dialog is open, five times one after the other | Each read answers within 1.5 s with `renderer` `not_answering` and `paused` true. The browser before #799 took up to 2.4 s for the first | #799 |
| `pausing`: a stop in a function named `'f\ud800n'`, and a thrown `'bad \ud800 text'` | The stop is reported at once, U+FFFD stands for the half with `lone_surrogates` 1, the thrown value is in `pause.exception`, and `resume` lets the page go on. Before #778 the page stood still and no state said so | #778 |
| `pausing`: a `Uint8Array` over a 16 MiB WebAssembly memory, and an array of 10,000 elements | The first, the middle and the last page of 1,024 rows each answer within 1.5 s, `total` is the object's own, and the last element is there. The browser before #778 answered nothing, held the page, and called 4,096 the total | #778, V8 `0055` |
| `pausing`: a variable a closure does not use, a `let` before its line, a scope with one lone surrogate, a Map, a Set, a Promise, a class with a private field, the locals of a WebAssembly function, a stack of 300 frames and a stop after an `await` | `unavailable` for the first two, where the browser before #778 said `undefined`. The rest of the scope beside the odd string, and `ok` for the expression that returned it. `[[Entries]]`, `[[PromiseState]]`, `[[PromiseResult]]` and `#secret` as rows. `41` with `i32` and `-3n` with `i64`. An object that opens in the 301st frame. `async_stack` with the cause `await` | #778, V8 `0055` |
| `pausing`: a page with its own `Error.prepareStackTrace`, stopped where it throws an Error, beside an Error whose `message` is a getter, one with a Proxy as its prototype and one whose `name` and `message` are objects with a `toString` of the page; and a module that never comes to its last export, stopped by a condition with `import.meta` | The page counts how often its formatter, getter and trap ran, and the count is `0` after the stop, its scopes and the opened Error were read. The texts are `Error: kept` with its frames, `Error: [message not read]`, `Error [name not read]: kept` and `Error [name not read]: [message not read]`, and the Error's `stack` is an `accessor`. The first export of the module is `1` and the last is `unavailable` with `ReferenceError: later is not defined`. The browser before #778 counts `5`, and answers `unknown_object` for the module | #778, V8 `0055` |
| `pausing`: the condition `rounds ===`, a script that is not there, the condition `nowhere.x > 1`, a breakpoint by `url`, a release while paused, and a second document selected over the first | Two refusals with their `reason`, `condition_error` on the breakpoint that threw, a stop at the breakpoint by URL, `resumed` true from the release, and `replaced_document` naming the first document | #778, V8 `0055` |
| `pausing`: a page in one script that loops for six seconds, asked for its state, a breakpoint and a pause in the middle of it; then a page behind `alert()`, selected and not stopped | In the loop each command answers within 1.5 s, `renderer` is `answering`, the pause stops in the loop's own line, and after `resume` the page stops at the breakpoint. Behind the dialog `get_native_debugger` answers within 1.5 s with `renderer` `not_answering` and the document it holds. Before #778 that page read as `unknown` with no document after 2 s | #778 |
| `pausing`: a same-process iframe that runs nothing, selected beside a parent with a timer: a breakpoint, then `pause`, then `resume` without a `lease_id`, then the iframe's own script | `pause_pending` is true while the parent's timer goes on, and `get_events` has no `debugger_paused` record of it, before `resume` or after. `resume` answers `ok` with `resumed` false, and `pause_pending` is false. The iframe then stops at the breakpoint, with reason `breakpoint`, and not earlier. The browser before #778 answers `not_paused` | #778, V8 `0055` |
| `pausing`: the Console listed without a break while a page opens itself 60 times, then a command that runs `frameElement.remove()` in its own frame; a Disconnect while a synchronous request holds the page; a Map, a Set, a RegExp and a TypeError in the Console | Every listing answers within 1.5 s and `6 * 7` is `42` afterwards, in the page and in the parent of the removed frame. The browser before #778 lost the Console for the rest of the session. That Disconnect is `504`, and the Console lists again within 7 s with the page still held; a browser without the listing flag of #778 stays `busy` until the page is free and keeps its connection. The values read `Map(1)`, `Set(1)`, `/ab/g` and `TypeError: tt`, and the Map opens to `[[Entries]]` | #778 |
| `pausing`: a command sent to a page whose own script keeps its thread for three seconds, as `evaluate` and as `runtime`; the same with Stop after a second; and one to a child frame of another site that its parent sends elsewhere meanwhile | The first two are answered with their own value after the three seconds, and ran once. The stopped one says `Stopped before it began; nothing ran` within 1.5 s, while the page is still busy, and never runs. The last is `stale_target`, says that nothing ran, and never runs. The first browser of 2026-12-23 threw every command away that the page did not begin within half a second, as `command_outcome_unknown` | #799 |
| `pausing`: a command sent while the page has a `confirm` open. It needs the Accessibility permission, else it is `SKIP` | While the command waits, `get_native_console` has `command` `running` and `dialog` with kind `confirm`, and its `message` says to answer it. After `answer_dialog` the command answers with its own value and ran once. The tools before #799 name no dialog there | #799 |
| `pausing`: a document that goes while it is stopped, although another tab or frame keeps its page process: a frame of another site that its parent removes, a tab closed behind the one it opened and one in front of its opener, a popup window that is closed, and one that an opener in another process closes. All but the first need the Accessibility permission, else they are `SKIP` | The state holds no document within the time a page takes to close, `last_clear` is `navigated`, and the page that shares the process runs on. `get_events` has one `debugger_attached` record with phase `detach` and reason `navigated` for each. The first browser of 2026-12-23 kept `paused` true for the closed ones, with `last_clear` null, and the other page stood still until another document was selected or the lease ended | #799 |
| By hand, in a session with `--native-debugger`: an owned page with a button that opens a second page of the same site in a window of its own. Select the second page, `pause` it, and close its window with the mouse. Do it once more and end the session instead | The second window goes at once or after the second Chromium gives a page to close, `get_native_debugger` reads `last_clear` `navigated`, and a button of the first page works. The session ends as quickly as one without a stop, and its summary names no loss | #799 |
| By hand, in the app: an owned page with a button that keeps its thread for 20 seconds, connected in the Console. Press it, wait three seconds, and run `1+1`; press Stop. Press the button again, run `2+2` and let it be. Press it a third time, wait three seconds, and choose **Disconnect**. Connect again, send a command that loops for ten seconds with `reb-api` on the same `session_id`, and run `3+3` in the panel meanwhile | Before `1+1` is sent the panel says that the page is busy. After Stop the result says at once that nothing ran, and Run is back. `2+2` gives `4` when the page is free. Disconnect is answered within seven seconds, with the page still busy: it says that nothing was done and to try again, the badge stays **Connected** with the document selected, and it works once the page is free. In a disposable browser it works at once. `3+3` is marked refused, with `Another native console action is running.`, the badge stays **Connected**, and the panel goes on when the other command has returned | #799 |
| By hand, with the interface of a running session opened in Chrome (`~/.config/origin-trace/reb-api.endpoint` holds its address): an owned page with a button that keeps its thread for 20 seconds, connected in the Console. Press it, wait three seconds and choose **Disconnect** | It is answered within seven seconds, with the page still busy, as in the app. Up to v0.6.1 such an answer had status 408, after which Chrome sends the request again by itself: Disconnect was answered only when the page was free | #804 |
| By hand, in the app: an owned page connected in the Console. Run `await new Promise(r => setTimeout(() => r('late'), 3000))` and at once `1 + 1`; then `await 7`, `await Promise.reject(new Error('no'))`, `const answer = await fetch('/')` and `answer.status`; then `fetch('/')`; last `await new Promise(() => {})` and **Disconnect** | No **Await** has to be pressed for the typed ones. `1 + 1` gives `2` before `'late'` comes, and `'late'` takes the place of its own promise. The others give `7`, the error `no`, `undefined` and `200`. `fetch('/')` stays a promise with an **Await** button. Disconnect works at once, the last command reads **Stopped waiting** a second later at most, and no row changes after that | #799 |
| By hand, in the app: an owned page that fetches something from its own server every second, and has a button that keeps its thread for ten seconds. Run `1 + 1` in the Console, press the button, run `2 + 2` and press Stop; let the page fetch three times more. Open Experiment activity | Every fetch after `1 + 1` says `After evaluation request` with the number of `1 + 1`, those after the stopped `2 + 2` too. The browser before #799 named the stopped one | #799 |
| By hand, in a session with `--native-debugger`: an owned page with an iframe of its own site, the iframe selected with `select_document`. End the page's process in Brave's Task Manager. Then the same with the page stopped by `pause` | `get_native_debugger` reads `document` null and `last_clear` `peer_lost` both times. The browser before #799 sometimes read `navigated` | #799 |
| By hand, in a session with `--native-debugger`: an owned page with a button and a same-process iframe whose own button calls a script function and a WebAssembly function. Open DevTools on the page and set there the event listener breakpoint `click`, a line breakpoint in the iframe's function and one in its WebAssembly function. Then `native_debugger_action` `select_document` on the page and `pause`, and press the iframe's button twice before the page's own | DevTools stops at every breakpoint in the iframe both times, and **Step over** there goes to the next line. `pause_pending` stays true and `get_native_debugger` reads `paused` false until the page's own button is pressed; then it reads `paused` with reason `pause`. After `release_document` the same presses stop in DevTools as they did before the selection | #792, V8 `0055` |
| By hand, in the app: any owned page that has a Map, a class with a private field and an array of 10,000 elements in one function, and a page before it in the tab's history | Choose **Allow pausing** for the document in the debugger sidebar of Sources and set a breakpoint in that function. At the stop the Map opens to its entries, `#` rows are listed, and **Show more** loads the next rows of the array. Then use the browser's own Back button while the page is stopped. Either the earlier page loads and the sidebar shows no document, or nothing moves until **Resume** and then it does. A page that says it crashed is a failure | #778 |
| `sockets` | Every WebSocket of the page, its dedicated, shared and service worker and its `WebSocketStream` is one row of type `socket`; its log holds the messages our server saw and sent, in order, with their digests and sizes on the wire (text, binary, empty, 3 MiB, 2,000 small ones, with and without compression, with a ping between them); `websocket_closed` names the side that ended it, also for a refused, an unanswered and a dropped one, one whose frame went away and one still open at the time limit, which goes on afterwards; of two connections the page closes with 4001 while it is behind with reading, the server gets its own 1000 back when all its messages fitted into one pipe (`behind`) and 4001 when they did not (`unread`), as without a session; the headers of the handshake are the server's; the one the page's policy refused says so; `get_session_completeness` names no loss. A session without content keeps numbers and sizes and no byte of a message | [Native WebSocket records](../../protocol/native-websocket-v1.md), Chromium `0077` and `0078` |
| A content session with [filter lists](brave-filter-lists.md) `loaded`, on a page of our own that opens a WebSocket to a host the lists block | One row that ends in `request_failed` with `blocked_by_shields` and -20, `websocket_closed` closer 5, and no handshake recorded. The page's own `close` event is the 1006 it gets without a session | Brave `0030` |
| A content session on a page of our own that opens a WebTransport session and an `RTCPeerConnection`, both to a port of 127.0.0.1 | `get_session_completeness` names one connection of each as not recorded (`capture_exclusion` classes 73 and 74), and no address of either | [What a session leaves out](../../protocol/native-websocket-v1.md#what-a-session-says-it-left-out) |
| The `sockets` page in a complete and in a light recording | Its connections and messages are stored as in a plain session, every stream of the recording is whole, and `reb-replay` ends in `matched` | [Complete recording live check](complete-recording-live-check.md) |
| The light recording of the `sockets` page, whose `send(bytes.subarray(1))` gives a part of a buffer. Then an owned page that gives a part of a buffer to a call that writes into it (`crypto.getRandomValues`, `TextEncoder.encodeInto`, `AudioBuffer.copyFromChannel`), and reads the whole buffer after | `list_recording_streams` answers `held` for the `inputs` of every stream, and no `host_buffer` record has reason 10. The second page's replay is `matched` too, and what the call wrote is in the recording. Before this patch the first page's inputs were not held, though the browser only read | V8 `0053` |
| Complete and light, an owned page that sends its server `error.stack` and `error.message` of `new URL('::')`, `document.createElement()`, `fetch('http://[')` and `new Response('{').json()`. Then the same page recorded by a browser of before V8 `0053` | `reb-replay` ends in `matched`, and `--values` at a `switch` behind each `catch` gives both texts as the server got them: the first line of the stack is `TypeError: Invalid URL` where the message is `Failed to construct 'URL': Invalid URL`. The older recording is `matched_incomplete` (exit code 5), `recording_lacks` names the text of the stack, and every state behind the read has `"agreed": false` | [The first line of a stack](../product/replay-tool-v1.md#the-first-line-of-a-stack), V8 `0053` |
| Complete and light, an owned page that calls `controller.abort()` in one function and, in others, reads `signal.reason`, its `name` and its `stack`, calls `throwIfAborted()` and catches the `fetch` it gave the signal to. Then one that clones an object with getters in objects, arrays and Maps inside it, beside an instance of `class Sub extends Array {}` | `reb-replay` ends in `matched`, with the page's own values. The `stack` of the reason has the lines of the `abort()` and none of the function that read it. Before this patch the first page was `left` and the second `refused` | V8 `0053` |
| Complete and light, an owned page that posts to its server what each of these gave: `Math.max(...list)` in one function, called with 3, with 500,000 and with 2 numbers; `String.fromCharCode.apply(null, bytes)` of 200,000 bytes, which falls back to parts; the length at which `Math.max(...list)` and `String.fromCharCode(...list)` first throw when the list grows by one number each time; the number of calls that a function of WebAssembly counts in an exported global while it calls itself until the stack is full, once directly and once through a function of JavaScript | `reb-replay` ends in `matched`, and `--values` at a `switch` behind them gives what the server got: only the calls that threw in the page throw in the replay, and the counts are the page's, to the call. `guesses` and `recording_lacks` are empty. A light recording by a browser of before this patch is `matched_incomplete` where the page met a full stack in one of V8's own functions | [Where the stack ran out](../../protocol/native-recording-stream-v1.md#where-the-stack-ran-out), V8 `0054` |
| Light, five times each: the site shapes `probe` and `observed`, and an owned page of `const down = (n) => { try { return down(n + 1); } catch (error) { return error instanceof RangeError ? n > 100 : false; } }`, once with that handler and once each with `list.push(n)`, `String(error)` and `Object.keys({n})` in it, called four times so that a compiler takes it | `matched`, with the page's own answer, and nothing in `recording_lacks` about a full stack. `observed` gives the same answer in all five sessions and in an ordinary run. Before this patch was changed in place, `probe` was `left` with "the page ran out of stack at another place" when the process had its stack in an unlucky place | [A full stack](../product/replay-tool-v1.md#how-it-is-played), V8 `0054` |
| Complete and light, an owned page that asks for `new WebAssembly.Memory({initial: 1})` 400 times and stops at the first refusal, then for `new ArrayBuffer(2 ** 32)` and for `new ArrayBuffer(8, {maxByteLength: 2 ** 34})` the same way, and keeps them all | `matched`, with the page's own counts and messages. The recording has one `host_read` of kind 5 for each of the three refusals, with the number of the request as its third word. Run it twice: the machine refuses at another number each time, and the replay follows | [`host_read`](../../protocol/native-recording-stream-v1.md#outside-inputs), V8 `0054` |
| Complete and light, an owned page that keeps the `stack` of what each of these gave: `crypto.subtle.digest('none', bytes)` awaited through an arrow without a block, `new Image().decode.call(1)`, `Response.prototype.json.call({})`, a `DOMException` that the page throws in a getter of an options object, in the iterator given to `new Headers` and in the constructor of a custom element, and `AbortSignal.abort().throwIfAborted()` in a `try` | `matched`, with the page's own texts. Where the page threw the object, `===` with the one it catches, or that `window.onerror` hears, is true in the replay too | V8 `0053` |
| Complete and light, an owned page on 127.0.0.1 with a frame from `localhost` and a frame with a `data:` address, and a page in the frame from `localhost` that compares `top.location` with its own `location` first of all. In a `try` the outer page reads `contentWindow.document`, `.name`, `location.href`, `'x' in contentWindow` and `String(contentWindow)` of each, then `length` and `closed`, and posts a message to each | `matched`. Each refused read is the browser's `SecurityError` with the page's text, never V8's `TypeError: no access` | V8 `0053` |
| Any recording of this build, played by the `reb-replay` of the same build and by one of an earlier build | In `replay.json` of the first, `sources` has the same `recorded` and `program`. The second's differ, and where it left the recording or was refused, `why` says that it was not built from the sources of this browser. A program from before V8 `0056` has no `sources`, and `tools/replay-recording.py` says that it is older | [The digest of the sources](../../protocol/native-recording-stream-v1.md#the-digest-of-the-sources), V8 `0056` |
| A page of our own that takes one 100 MB message and then sends one, and one that echoes 20,000 small ones, each with and without a session | The browser process's footprint (`proc_pid_rusage`, or `footprint`) grows by about 32 MiB with the first large message: the 24 MiB its streams share, 1 MiB for the connection and what the allocator keeps. The page must not put the message into a typed array (`crypto.subtle.digest('SHA-256', event.data)` takes the `ArrayBuffer`), or it is stored a second time as a runtime buffer, which the browser process maps whole; look for a `runtime_typed_array` artifact of the message's size when the growth is larger. Note both round trip times beside each other | [Off and never blocking](../../protocol/native-websocket-v1.md#off-and-never-blocking) |
| A content session on a page of our own with two `WebSocketStream`s, whose server sends 64 messages of 16,384 bytes at once. The page reads none. It calls `close()` on the first. For the second the server resets the TCP connection and the page then writes twice | `closed` of the first settles when it does without a session: after about 60 seconds, when Chromium stops waiting for an answer that lies behind the unread data. `closed` of the second rejects as soon as without a session, right after the second write. Both logs hold a whole prefix of what the server sent, more than 131,000 bytes, with no hole; the closers are `page` and `network`, and neither connection is `still_open` | [Where it is watched](../../protocol/native-websocket-v1.md#where-it-is-watched) |
| A content session on a page of our own with a `WebSocket` whose server sends ten messages of 20,000 bytes and then ends its process, once while the page runs one task of 10 seconds and once while it is paused in the debugger for 10 seconds; each also without a session | The page gets all ten messages and then the `close` event with 1006, as without a session. Closer `network`, ten received, none lost | [Where it is watched](../../protocol/native-websocket-v1.md#where-it-is-watched) |
| A page of our own, once in a content session and once without a session, whose server sends messages of 20,000 bytes and closes with 1000. For 6, 10, 13 and 40 messages each: a `WebSocketStream` that reads nothing and calls `close({closeCode: 4001})` after 400 ms, and a `WebSocket` whose page is busy for 400 ms and then calls `close(4001)` | The page is told the same end and the server gets the same code with and without the session. With 6 messages (120,000 bytes, which one pipe holds) the server gets 1000 back and never 4001, and the closer is `server`. With 13 and 40 it gets 4001, and the closer is `page`. With 10, which lies between, it gets 1000 back and the page of the stream hears of the end about two seconds later, not at once | [Where it is watched](../../protocol/native-websocket-v1.md#where-it-is-watched) |
| A page of our own whose server sends 8 to 14 messages of 20,000 bytes and closes with 1000, while the page is busy for 400 ms and then sends five of 60,000 bytes and calls `close(4001)`. At least 100 connections in a content session and 100 without one, in turns and not in blocks | The table of how many of the five the server got is the same for both within chance: 4 in about nine of ten, and 5 or 2 about as often. (Before, a session had 5 in 24 and 2 in 21 of 114, against 7 and none of 113.) For every connection `clean` in the store is the `wasClean` its page was told. The messages the store calls sent are those the server got, in order, and where it has one more, `sent.wire_bytes` is null | [Where it is watched](../../protocol/native-websocket-v1.md#where-it-is-watched), Chromium `0077` |
| A content session on a page of our own with a `WebSocketStream` that writes 60,000 bytes and reads nothing. Its server sends 8 to 16 messages of 20,000 bytes and closes with 1000, and 300 ms later the page goes to another one. A second tab keeps a connection open | The network service process has the same PID before and after, and the second tab's connection goes on. Where the page's pipe did not take all messages, the row ends in `request_failed` with -3 and closer `server` | [`websocket_closed`](../../protocol/native-websocket-v1.md#websocket_closed-type-58), Chromium `0077` |
| A content session on a page of our own that sends five messages of 60,000 bytes and leaves at once | The server gets the first of them, and the log has these and what else had left the page, in order. Where that is more than the server got, `sent.wire_bytes` is null | [`websocket_closed`](../../protocol/native-websocket-v1.md#websocket_closed-type-58), Chromium `0077` |
| A content session on a page of our own whose server sends a text frame of 5 bytes without its FIN bit and then resets the TCP connection. Then `export_requests_har` of that row with `credential_values=1` | `get_websocket_messages` has the message with `complete` false and `missing` `unfinished`. The archive has the same word on the message and in `_reb.missing` of the entry, and says `complete` false and `incomplete_entries` 1 | [Request HAR export](../../protocol/http-api.md#request-har-export) |
| `new WebSocket('ws://reb:reb@127.0.0.1:PORT/')` on a page of our own, to a server that answers 401 with `WWW-Authenticate: Basic realm="reb"` and `X-Reb: first`, and the second handshake 403 with `X-Reb: second` | One row with two handshakes sent, one `response_started` of status 403 and stored response headers with `X-Reb: second` and nothing of the first answer; closer `network`, status 403 | Chromium `0077` |
| A page of our own over HTTP/2 with extended `CONNECT` (Node's `http2` with `enableConnectProtocol`, and a certificate the fresh profile trusts) that opens a `wss` connection to its own host | `response_started`, `websocket_opened` and `websocket_closed` say 200, the messages are stored, and the row completes | [The records](../../protocol/native-websocket-v1.md#the-records-of-one-connection) |
| A page of our own with an open WebSocket that goes to a second page and back with `history.back()` | Closer `page_gone`, `request_failed` with -3 and every message up to then. The page's `close` event and its `pageshow` are those it gets without a session | Chromium `0078` |
| A page of our own with one open WebSocket and one whose server never answers, while the network service process of that browser is stopped by its PID | Both rows end in `request_failed` and closer `network`; new connections of the page open and are recorded | Chromium `0077` |
| A session started again after a browser that was killed while it reopened its windows | The window opens with no macOS question about reopening windows and with no tab but the start page. `reload` answers `confirmed: true` and the page's server gets the request; `back` on a first page is refused as disabled. With a file's save box open, `reload` and `back` answer 409 `dialog_open` | the solver walk of v0.6.2 |
| `tools/vmre.py inputs` on an owned page whose first script reads `navigator.hardwareConcurrency` | Five runs of five list it with its value, exit status 0 | the solver walk of v0.6.2 |

When a check passes, move its claim to `ACCEPTED_LIVE`, rewritten to what the run
showed, as the pins before did. A row that fails is a browser bug: fix it before
the pin, or delete the claim and say so in the pin PR.

### 8. Package, pin and publish

1. Build the distribution from the same checkout, at the same commit
   ([section 1](#1-build-and-package-the-browser)): `build-brave-distribution.sh`,
   then `package-brave-distribution.sh v0.6.2`, then the replay program from the same
   output folder. In a fresh checkout Brave's `ads_internals_ui` can read
   `bat_ads.mojom.m.js` before the target that writes it has run, on which it does not
   depend, so a first distribution build can stop with
   `Can't resolve '.../bat_ads.mojom.m.js'`, as the v0.6.1 one did after two hours.
   That is an order, not a source error: write the file with

   ```sh
   (cd "$WT/src" && PATH="$PWD/brave/vendor/depot_tools:$PATH" autoninja -C out/Static_arm64 \
     gen/brave/components/services/bat_ads/public/interfaces/bat_ads.mojom.m.js)
   ```

   and repeat `build-brave-distribution.sh`, which resumes.
2. Extract the ZIP and work with the extracted app from here on: it is the browser
   that is published, and the one without debug checks. Repeat on it the last two
   commands of step 6 and `make live-acceptance-check`, and measure the twin runs with
   it. Then pack [the replay program](#the-replay-program), run the rows of step 7 that
   replay a recording, and let the packaged app find a VM. Last, record identity and
   provenance ([section 2](#2-record-identity-and-provenance)).
3. Upload both ZIPs and the provenance to a new prerelease, for example
   `brave-0.6.2-<short build commit>` ([section 3](#3-host-the-browser-assets)).
4. Open the pin pull request ([section 4](#4-fill-the-reviewed-pin)). In the same
   change, move each release note claim in `PENDING_LIVE` in
   [`write-release-pair.py`](../../tools/write-release-pair.py) that a check
   confirmed to `ACCEPTED_LIVE`, and delete the rest. The pair writer refuses a
   new browser build while any claim is pending, so the release check fails
   until this is done. The pin pull request must change no browser input.
5. Merge it with a merge commit, then dispatch `release.yml`
   ([section 5](#5-validate-and-publish)).

### Issue map

| Issue | On v0.6.2 |
| --- | --- |
| #434 debugger, #435 tracking | Close with the pull request that brings the last debugger fixes to main. The `pausing` rows of step 7 and the #434 rows of `content` passed on a development build of these sources. What is left is in [Acceptance still required](../product/native-debugger-v1.md#acceptance-still-required) |
| #663 what Shields injected and blocked | Closes the same way: its two rows of step 7 passed on 2026-12-24, and Sources now lists the copies a stack kept of Shields' scripts with them |
| #681 dispatch sites of a service worker | Closed. In 24 of 24 starts the site recorded, so the configuration came before the script |
| #683 light recording, #689 replay | Close the same way. What a replay still refuses is in [What it refuses](../product/replay-tool-v1.md#what-it-refuses) |
| #694 last counts at a stop | Closes the same way. The rows of step 7 that name it passed on a development build |
| #743 `error.stack` of a `DOMException` and arrays with named properties | Closed. Its row of step 7 passed, complete and light |

The rows of step 7 still have to pass on the release build. Open an issue again when one
does not.

## 1. Build and package the browser

On the build workstation, from a pinned and synchronized checkout at the commit
that will be recorded as `build_source`:

```sh
cd "$REPO"
export REB_BRAVE_DIRECTORY="$WT/src/brave"
./scripts/build-brave-distribution.sh
./scripts/package-brave-distribution.sh v0.6.2
(cd "$WT/src" && PATH="$PWD/brave/vendor/depot_tools:$PATH" \
  autoninja -C out/Static_arm64 v8:reb-replay)
```

The packager prints the ZIP's SHA-256. The last command builds
[the replay program](#the-replay-program) with the arguments of the packaged
browser. After this, the browser inputs listed in
[`scripts/prepare-release-brave.sh`](../../scripts/prepare-release-brave.sh)
(`browser`, the Brave scripts and their four checkout helpers) must not
change before the release, or CI refuses the pair.

## 2. Record identity and provenance

Extract the ZIP into a fresh directory, then read the app's CDHash and version:

```sh
zip=build/Brave-Browser-Development-v0.6.2-macos-arm64.zip
check="$(mktemp -d)"
ditto -x -k "$zip" "$check"
app="$check/Brave Browser Development.app"
codesign --verify --deep --strict "$app"
cdhash="$(codesign -dvvv "$app" 2>&1 | sed -n 's/^CDHash=//p')"
version="$("$app/Contents/MacOS/Brave Browser Development" --version)"
```

Pack [the replay program](#the-replay-program) with that app next, because the
provenance records its ZIP too. Then write the provenance:

```sh
python3 tools/write-brave-provenance.py \
  --zip "$zip" \
  --sha256 <SHA-256 printed by the packager> \
  --source-commit <full build_source commit> \
  --build-args "$WT/src/out/Static_arm64/args.gn" \
  --executable-version "$version" \
  --cdhash "$cdhash" \
  --replay build/reb-replay-v0.6.2-macos-arm64.zip
```

Leave `--replay` out for a browser that is published without its replay program.

[`write-brave-provenance.py`](../../tools/write-brave-provenance.py) is
deterministic and offline. It writes
`Brave-Browser-Development-v0.6.2-macos-arm64.provenance.json` beside the ZIP,
refuses to replace an existing file, and prints the record's SHA-256. It:

- verifies the ZIP name and SHA-256 and records its size;
- reads the Brave, Chromium, V8 and depot_tools pins from
  `browser/config/*.rev` at the build commit, not from the working tree;
- records the effective `args.gn` assignments, following its
  `//out/.../args_generated.gni` import, and refuses anything other than a
  static, non-official, non-debug arm64 development build with the updater and
  Sparkle off, or one that re-enables bundled Brave services;
- redacts credential-named build arguments and local home paths;
- checks that the executable version matches the pinned Chromium major and
  Brave minor version;
- takes the record of the [replay program](#the-replay-program) with the digest and
  size of its ZIP into `replay_program`, and refuses one that was packed for another
  release, build commit, set of pins or CDHash;
- names in `carried_from` the builds this one was carried forward from, with the
  digests of their receipts. It reads them from
  `build/integrated-brave-complete.json`, so run it in the source checkout that
  built the browser. It refuses the receipt of another commit or workspace, and
  says so when there is none.

`write-brave-provenance-test.py` covers these cases with synthetic inputs.

### The replay program

`reb-replay` plays only what the browser it was built with recorded, so a release has
both from one build. It is a third asset of the browser's prerelease,
`reb-replay-v0.6.2-macos-arm64.zip`, pinned beside the browser. The release workflow
puts its folder into the app at `Contents/Resources/reb-replay/`, where the backend looks
first, so whoever downloads the release has it with nothing to do:

- **In the app, and not a second download.** macOS opens a downloaded app from a folder
  of its own (App Translocation) until it is moved, and there nothing stands beside it.
- **In `Resources`, and not beside the backend.** The program looks for V8's data beside
  itself, and a data file in `Contents/MacOS` counts as code without a signature, which
  a strict check of the app refuses. In `Resources` the app's own signature seals every
  file.
- **On the prerelease, and not in the browser's ZIP.** The browser is opened and signed
  as one bundle, and it needs none of it.

Pack it on the build workstation, after the browser is extracted to `$check`
(section 2) and before its provenance is written. First the dumps of the
globals and a light recording of an owned page, both with that very browser. The page
`guest` holds a VM, so the same recording checks the finished app below:

```sh
node tools/global-shape/collect.mjs --page full --constants \
  --browser "$app/Contents/MacOS/Brave Browser Development" --out "$check/globals"
python3 tools/first-real-recording.py --light --keep --case guest \
  --brave-binary "$app/Contents/MacOS/Brave Browser Development" --sessions-root "$check/recorded"
python3 tools/package-replay-program.py v0.6.2 \
  --build "$WT/src/out/Static_arm64" --source-commit <full build_source commit> \
  --browser "$app" --globals "$check/globals" \
  --session "<the session folder it kept>" --confirm-offline-execution
```

[`package-replay-program.py`](../../tools/package-replay-program.py) reads the build
folder and changes nothing in it. It refuses dumps of another browser (by CDHash), of a
machine without an Apple graphics processor
([why](../product/value-replay-v1.md#what-of-a-dump-is-the-machines)) or without
`--constants`. It strips the local symbols (52.5 MB become 34.6 MB), signs the result
ad hoc, adds the notices of V8, of all that is linked into it and of Rust's standard
library, and has the packed program replay the session. Each thread has to match, and
the digest of the V8 sources in the recording has to be the program's own, or no ZIP is
written. The same inputs give the same ZIP. It prints the SHA-256, which is
`replay_sha256` of the pin.

The ZIP holds `reb-replay/`: the program, `icudtl.dat`, `snapshot_blob.bin`, five dumps,
`LICENSES.txt` and `replay-program.json`. That record names the release, the build
commit, the browser's CDHash, the pins, each V8 patch, the digest of the V8 sources and
the digest and size of every other file. `tools/replay_package.py check` compares a
folder or ZIP with its record. The ZIP is 17.0 MB, and the app's ZIP grows by as much, from
29.4 to 46.4 MB.

Unpack it, run the rows of [step 7](#7-live-acceptance) that replay a recording with it,
then build the app with it and let the app find the VM. The workflow has no recording that
a real browser made, so it does neither. Release note claims rest on both, so they come
before the pin:

```sh
unzip -q build/reb-replay-v0.6.2-macos-arm64.zip -d "$check/packed"
# Here the commands of step 7 that replay.
REB_APP_REPLAY_PROGRAM="$check/packed/reb-replay" make app-build
python3 tools/check-packaged-replay.py --app "build/Origin Trace.app" \
  --session "<the same session folder>" --confirm-offline-execution
```

[`check-packaged-replay.py`](../../tools/check-packaged-replay.py) starts the backend of
that app on a copy of the session, tells it of no program and no dump, and starts the job
as the app does. It passes when a VM with readable steps came from the program in the app.
With `--expect-other-build` the session is one of another browser, and the job has to say so.

What macOS does with a downloaded app was tried on macOS 26.5 with an ad-hoc signed copy.
`spctl` rejects it, so macOS opens it only once the person allows it under Privacy &
Security, and nothing in it runs before that. The apps that had been allowed on that Mac
have the mark of it on the files inside too, the nested executables included. In a copy
with that mark on every file (`com.apple.quarantine` `03c1`) the job found the VM: the
program starts in the sandbox of the launcher as it does without. It also did so from a
read-only volume, which is what App Translocation makes of the app, and the strict
signature check still passed afterwards, since a job writes nothing into the app. The mark
was set by hand: no copy was allowed through the dialog, and none was started without it.

A pin whose `replay_sha256` is `none` pairs a browser without a replay program, as every
one up to v0.6.1. The app then says that none is installed.

## 3. Host the browser assets

Upload the ZIP, the replay program's ZIP and the provenance JSON unchanged to a prerelease in this
repository, as for `preview-0.3.2-6b984ab`. Never replace those assets later:
the pins below name their exact bytes.

## 4. Fill the reviewed pin

Replace every `PLACEHOLDER` in one change:

| Value | Where | Source |
| --- | --- | --- |
| `source_url` | pin block in `scripts/prepare-release-brave.sh` | `https://github.com/sunghoojung/reverse-engineering-browser/releases/download/<prerelease tag>` |
| `brave_sha256` | same block | SHA-256 printed by the packager |
| `provenance_sha256` | same block | SHA-256 printed by the provenance tool |
| `replay_sha256` | same block | SHA-256 printed by `package-replay-program.py`, or `none` when the browser is published without a replay program |
| `build_source` | same block | full build commit; it must stay reachable from `main` |

`brave_name` names the release the browser was built for, here
`Brave-Browser-Development-v0.6.2-macos-arm64`. It must be the Info.plist
version or an earlier one. While any value is unfinished,
`./scripts/prepare-release-brave.sh` lists it and exits before any platform,
network or filesystem work, and `tools/write-release-pair.py` refuses to write
the pair, so the release workflow cannot pass. For a new browser build the pair
writer also refuses while any release note claim in its `PENDING_LIVE` list has
not been moved to `ACCEPTED_LIVE` or deleted. Merge the browser build commit
into `main` with a merge commit, not a squash, so CI can diff against it.

### Reuse an unchanged browser

A release that changes nothing in the browser inputs can pair the previous
browser build again instead of building a new one. Keep the whole pin block,
including `brave_name`, `build_source` and both digests, and bump only the
application version. The browser ZIP and provenance keep the name and
`release` of the version they were built for, because the provenance digest is
pinned and the record cannot be rewritten. CI still refuses the pair if any
browser input differs from `build_source`. Set
`REVIEWED_BRAVE_TAG` in
[`publish-release-pair.py`](../../tools/publish-release-pair.py) to that
browser release; v0.5.2 paired the v0.5.1 build this way. v0.6.2 does not:
its browser inputs changed after the v0.6.1 build, so it builds a new browser
and its pin names v0.6.2.

## 5. Validate and publish

Run the local gate from [AGENTS.md](../../AGENTS.md#validation), including the
native app checks. The pull request runs
[`release.yml`](../../.github/workflows/release.yml) without publishing:

1. `make check`;
2. `prepare-release-brave.sh`: placeholder check, browser-input equivalence
   with `build_source`, pinned download and SHA-256 check, strict Brave
   signature, Brave CDHash equal to its provenance record, and `--version`. When the
   pin names a replay program, the same for its ZIP, whose record has to be the one in
   the provenance;
3. the app build with that program (`REB_APP_REPLAY_PROGRAM`) and its strict signature
   check;
4. the packaged launcher with the extracted Brave, native close/Quit,
   live-session startup XCUITest and rendered UI checks;
5. `write-release-pair.py`: pair provenance, checksums and release notes. It refuses
   the pair when the pin, the browser's provenance and the files in the app's ZIP do not
   agree on the replay program, or when one of them has it and another has not.

After merge, manually dispatch `release.yml` with the full `main` commit as
`source_sha` and `v0.6.2` as `release_tag`, or push the `v0.6.2` tag at that
commit. Only `v0.6.2` is admitted (`REVIEWED_TAG` in
[`publish-release-pair.py`](../../tools/publish-release-pair.py)). The publish
job creates the tag, uploads the assets to a draft release, verifies the draft's
remote sizes and digests, and only then publishes it. A draft that fails
verification is deleted. A published release that then fails its check is
withdrawn to a draft for inspection rather than deleted. A rerun adopts a tag
that names the same tested commit and has no release, and replaces only a draft
with this exact source and title. It never replaces an existing release, a tag
at another commit, or anyone else's draft. Every publishing run, manual or tag
push, shares one concurrency group, so two cannot publish at once.

Release assets: `Origin-Trace-v0.6.2-macos.zip`,
`Brave-Browser-Development-v0.6.2-macos-arm64.zip`, its `.provenance.json`,
`Origin-Trace-Brave-v0.6.2.provenance.json` (schema
`origin-trace-release-pair-v2`) and `SHA256SUMS-v0.6.2.txt`. The replay program is in
the app and is no asset of its own; `replay_program` of the pair's provenance names its
ZIP on the prerelease. The release notes
are generated by `write-release-pair.py`.

## Live sessions and the browser identity

Origin Trace starts a live session directly with the Brave Browser Development
build it finds (beside the app, `REB_BRAVE_BINARY`, or a registered
application). There is no pairing prompt, so developer builds start the same
way, with one exception: the launcher refuses a build that does not define
every native V8 flag the session requests. V8 ignores an unknown `--js-flags`
entry and every later one, so a stale build would otherwise capture without
quiet mode or dispatch evidence and report nothing. The release pins its
browser by bytes instead: the ZIP and provenance SHA-256 digests in the reviewed
pin, and the CDHash recorded in the provenance.
A Brave version string cannot identify the build, because every build from one
Brave pin reports the same version; the v0.3.0 browser from the same `v1.95.52`
pin also reports `151.1.95.0`. The CDHash seals the nested frameworks and
resources, survives ZIP extraction and moving the app, and changes with any
rebuild, so `prepare-release-brave.sh` compares it with the extracted app. The
release workflow runs the live-session startup XCUITest with an unsigned fake
browser and the native V8 switches off, because the fake contains no V8.
