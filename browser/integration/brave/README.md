# Brave Integration

This directory is the tracked source of truth for changes applied to Brave.
The large upstream checkout lives at `browser/worktree/src/brave` and remains
ignored by the parent repository. Project-wide authorization and capture policy
is in [SAFETY.md](../../../SAFETY.md); this guide describes the
browser integration's enforcement details.

## Research build without bundled consumer services

Patch 0014 disables Brave Talk, Wallet, News, Rewards, Leo AI and both VPN
architectures at build time using the pinned upstream's existing feature flags.
The related VPN panels/helpers and Leo agent/tab-management features follow their
parent flags. These are build defaults, not profile preferences or runtime UI
hiding. A generated `args.gn` can still override a default. The integrated
build rejects that file when any of the seven flags is `true` unless it also
sets `reb_enable_bundled_brave_services = true`. That marker is accepted only
when at least one of those seven flags is `true`. Talk, Wallet, VPN, Leo,
Rewards, and News remain
in a browser that was already built; they leave the running UI only after a
rebuild from these defaults.

This does not remove all Brave/Chromium network traffic or provide an
Ungoogled-Chromium privacy guarantee. Shields, browser security updates, Safe
Browsing, ordinary browsing and the REB observation controls are unchanged.
Existing installed browsers are unchanged until rebuilt. No profile data,
wallet, subscription or account is deleted or modified.

`python3 tools/check-brave-services.py` checks the tracked patch contract and
the args.gn samples. The integrated build also runs
`python3 tools/check-brave-services.py --args out/Component_arm64/args.gn`
after preparation creates that file. To evaluate the patched sources after
synchronizing the pinned Brave checkout, run
`python3 tools/check-brave-services.py --brave browser/worktree/src/brave --gn /path/to/gn`
to evaluate the actual patched GN files across desktop/mobile and
production/development and branding combinations. This uses minimal platform/branding stubs;
it does not replace a full Chromium build or the native runtime acceptance gate.

## GPU process responsibility on macOS

Chromium 157 has the GPU process disclaim TCC responsibility whenever the
browser is not its own responsible process (`kMacDisclaimGpuTccResponsibility`).
A terminal, an agent or Origin Trace's launcher always starts the research
browser, so every capture session took that path: the GPU process became its own
TCC client, and with the Brave build in a protected folder such as `~/Documents`
or `~/Downloads` it blocked opening its first library and never started. Canvas
readback, WebGL and compositing then waited on it indefinitely. Chromium patch
`0063` turns the feature off, so the GPU process inherits its launcher's
responsibility as it did before 157. It keeps its GPU sandbox, which bounds its
file access either way. A browser opened from Finder is its own responsible
process and is unaffected.

## Early native network capture

The source candidate now activates the existing opt-in transport before profile
startup and snapshots owned-profile request admission before Shields decisions.
It records bounded lifecycle metadata and explicit incomplete teardown/handoff
observations. See [the startup contract and coverage matrix](../../../protocol/native-network-startup-v1.md)
for paths the proxy cannot see (network v3 finishes service-worker, `data:` and
memory-cache answers in the renderer) and the required patched
browser build/runtime acceptance. Source/component checks do not prove complete
initial traffic capture.

## Native worker source foundation

The dormant dedicated-worker source foundation adds bounded native compile
observations for classic scripts and JavaScript modules. It has no production
activation or transport yet, and worker extraction has no CDP fallback.
Shared/service workers remain unsupported. See the
[status, privacy gates, identity contract, and release checklist](../../../protocol/native-worker-source-v1.md).

## Native worker metadata foundation

The separate dormant [metadata queue and projection](../../../protocol/native-worker-observation-v1.md)
models dedicated-worker lifecycle, compile identity and exact tagged direct-message
pairs without retaining message bodies. Patch 0011 adds disabled pinned Blink
observation points and carries a separate tag through direct in-process messages.
The dormant [authority and acknowledged transfer state machines](../../../protocol/native-worker-transfer-v1.md)
now define the document/partition lease and bounded batch contract. Service
observers, Mojo adapters, production controller, broker/UI adapter and activation
remain unimplemented.

## Native proxy-container foundation

The separate `proxy_policy` target provides dependency-free native policy and
group-intent validation. It is not linked to browser routing or enabled UI.
The separate `proxy_partition_adapter` target adds BrowserContext-owned,
one-shot snapshot restore and typed native proxy preparation. Successful
preparation still returns runtime-blocked; neither target is linked into routing.
Run `make native-proxy-policy-check` for offline policy/restore/group-transfer checks.
With an initialized, synchronized pinned Chromium checkout and generated build,
compile and run the native adapter suite from the Chromium source directory:

```sh
autoninja -C out/Component_arm64 brave/components/reverse_engineering_browser:proxy_partition_adapter_unittests
out/Component_arm64/proxy_partition_adapter_unittests
```

This suite evaluates native rules and parameter preparation without opening
network contexts or sockets. It is not ordinary repository CI or browser-level
transport/isolation coverage. See
[the v1 contract](../../../protocol/native-proxy-containers-v1.md) and
[pinned architecture](../../../docs/architecture/native-proxy-containers.md)
before adding a native network hook; ordinary groups do not isolate traffic.

## Native console

The disabled-by-default native console is a separate mutation path. Patch 0011
wires the browser session and per-frame renderer agent; the overlay owns their
Mojo contract and local transport, which carries every record whole. It evaluates explicit commands in a
selected main-world context. A disposable profile is the default. An explicit
live-capture binding evaluates in a document the capture browser is already
showing, keeps remote debugging, and does not exit that browser when the
channel drops. It still cannot set breakpoints, step, or inspect paused frames.
It creates no CDP endpoint and makes no undetectability guarantee. See
[Native Console v2](../../../protocol/native-console-v2.md) for ownership and
real-browser checks after rebuilding, and
[v4](../../../protocol/native-console-v4.md) for wire layouts and the bounds
that remain.
Eligible HTTP and HTTPS documents must belong to a profile directory immediately
inside the owned user-data root, including the fresh browser's `Default` profile.
The user-data root itself is not a BrowserContext profile path.
The explicit disposable root is resolved at startup to match Chromium's
canonical profile paths, including macOS `/tmp` and `/var` aliases. An invalid
root stays ineligible rather than admitting a fallback browser profile.

### Document-start scripts

Patch 0016 adds the separately armed document-start script experiment. It needs
`--reb-native-console-document-start` on the browser session; without it the
browser never advertises support, the registry refuses to bind a renderer, and
arming fails closed. The switch alone arms nothing.

The browser process owns the armed set and its output, retained up to 64 MiB
with a visible drop count. It pushes
the set over a process-wide Mojo interface bound in
`BindHostReceiverForRenderer`, as one read-only shared memory region every
renderer maps, so a renderer created after arming holds the set before its
first document commits without a per-process copy. It only counts a renderer as
ready once that renderer acknowledges the exact generation it can run, and it
binds every live renderer. A snippet runs until it returns; Remove, Clear, a
new arm or the end of the session sends Stop for the scripts it ends over each
renderer's IO-thread control pipe.

The renderer injects at main-world script-context creation, which Blink performs
before any script can run in that context. A same-origin commit from an initial
empty document keeps an existing context, so for that document it injects when
Blink clears the window object for the commit instead. Matching is the dependency-free
`common/native_console_document_start.h` decision shared with the browser and
the offline check: one exact serialized origin, exactly one frame kind, and an
optional literal path prefix. Workers, non-main worlds and non-HTTP(S)
documents are never reached. Snippet output is page-JavaScript observation,
never evidence. See
[Native Console v3](../../../protocol/native-console-v3.md).

## Pre-initialization patches

`patches/init/` holds brave-core backports that Brave's own initialization
needs, so `./scripts/bootstrap-brave.sh --init` applies them before Brave reads
`DEPS`. The synchronization script never reads or reverses this stack.

The stack is empty at the pinned Brave `v1.99.57`. Its only patch backported
brave-core [#40095](https://github.com/brave/brave-core/pull/40095), which
removed the `python3 -m pip` hooks that installed `cryptography` (used only for
Windows Widevine signing). Since depot_tools moved gclient to a `uv`
environment (`vpython.toml`, August 2026) that `python3` has no `pip`, so
`v1.95.52` stopped initializing at those hooks. `v1.99.57` ships without them,
so the backport no longer applies and was dropped. Bootstrap skips a missing or
empty stack.

## Layout

- `overlay/` contains complete authored files, mirroring their `brave-core`
  destination paths.
- `patches/` contains small edits to upstream-owned files.
- `patches/init/` contains brave-core edits that bootstrap applies before
  Brave's initialization; see [above](#pre-initialization-patches).

Every overlay file and every file a patch creates starts with the project
header, not the header of the upstream tree it lands in:

```cpp
// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.
```

The holder is the group listed in [`AUTHORS`](../../../AUTHORS). An upstream
header would credit Brave, Chromium or V8 authors with project code, and the
Chromium and V8 headers would put it under their BSD terms. Code adapted from
upstream keeps its upstream notice below the project header. Files a patch only
edits keep their upstream header. `make lint` runs
`tools/check-project-headers.py`, which refuses a missing or upstream header;
`--fix` rewrites one and rebases the later patches in its stack.

The V8 tests in CI run with debug checks on, and the release browser is built
without them. The `standalone-runtime-arm64` job therefore also compiles the
object of every `.cc` and `.tq` file the V8 patches touch with debug checks off
and ICU and Temporal on, without linking or running anything
(`tools/check-native-v8-runtime.py`). It does that with the Clang that V8's
`DEPS` pins, which is the browser's, and with its plugins on: they refuse code
that every other Clang takes, such as a field of a stack-allocated class. The
tests themselves are built with an official LLVM release that has no plugins.
The plugins hold V8 to fewer rules than Chromium's own code, and know its files
by a folder called `v8` in the path the compiler is given. The output folder of
this pass is therefore beside the `v8` checkout and not in it, and the pass
refuses a command that names a V8 file without that folder.
The pass takes the list from the patches and
fails on a file that no object is compiled from. It leaves out `test/` and
`src/wasm/interpreter/`, which the browser does not compile. Temporal is
compiled against the C++ headers of its Rust library, which itself is not
built. The Chromium and Brave patches are not covered; CI does not compile
them.

Keep V8 edits in `patches/v8/`, relative to the independent V8 checkout.
The synchronization script rejects destinations belonging to a nested Git
checkout before changing any stack. Each checkout must hold an ordered prefix
of its stack: the first patches applied and none of the rest. A temporary-index
replay, which includes added patch files, finds that prefix even where a later
patch edits lines an earlier one added, without rewriting the working tree or
real index on repeated builds.

Apply the tracked integration to the local checkout with:

```sh
./scripts/sync-browser-integration.sh
```

Initialize Chromium with `./scripts/bootstrap-brave.sh --init` first. The sync
command verifies the tracked Brave, Chromium, and V8 pins and plans all three
stacks before copying overlays, then applies only the patches after each
checkout's applied prefix. It never reverses a patch. A stack in any other
state, such as a later patch applied without an earlier one, is refused before
anything changes. A patch that fails to apply writes nothing, so the stack stays
a prefix and the next run resumes from it. Revision mismatches fail with the
current and expected commits without changing any checkout.

Sync, bootstrap, the integrated build and `advance-patch` take one lock per
upstream workspace (`.reb-source.lock` beside its `src/`) and refuse to run
while another holds it. When `build/integrated-brave-state.json` or an
interrupted build's intent records this Brave checkout, a direct sync (including
`make browser-sync` and the `brave-toolchain.sh` `gen`, `probe-check` and
`foundation-check` modes) passes the integrated build's state check, names its
expected result before changing anything and records it afterwards. It refuses
an unrecorded edit, an uncommitted integration checkout, or a changed integration
commit, so `adopt` and `advance-patch` stay available. A Brave checkout recorded
by a different integration checkout's receipt is not detected.

The integration now observes renderer request initiation and the browser-side
request, redirect, response, completion, and failure lifecycle. It reuses
Brave's production `BraveProxyingURLLoaderFactory` and client proxy instead of
installing a second interception layer. The capture boundary records metadata
and a bounded payload prefix only. Request payload prefixes contain the method
and destination host, not URL paths, queries, fragments, or credentials.
Browser lifecycle records also carry the top-level `FrameTreeNodeId` as a
session-local tab identifier. This lets Origin Trace organize requests by tab
and destination domain without capturing tab titles or URL paths.
Browser lifecycle records also carry Chromium's opaque 128-bit BrowserContext
token, which disambiguates Brave request IDs generated independently per
profile without exposing a profile path.

All probes remain dormant until a session-scoped, non-blocking, non-throwing
emitter is registered. Their inactive paths perform one atomic load, or the
fixed bound the component README's
[inactive path](overlay/components/reverse_engineering_browser/README.md#inactive-path)
table lists, and do not change browser behavior. Generated Blink Web IDL
callbacks observe an explicit
90-interface allowlist across Canvas, WebGL, WebGPU, Web Audio, browser, layout,
font, media, Permissions, Storage, and WebRTC surfaces. Generic DOM interfaces
use member allowlists so routine rendering calls do not flood the evidence.
Selected V8 Math functions, Intl constructors, locale-sensitive formatting,
and timezone-offset reads emit Runtime operations through V8's existing
use-counter callback. Each event records a fixed property or operation name and
never retains arguments or return values. Generated non-Canvas callbacks and
V8 counters deduplicate each native binding site after its first accepted
renderer-ring insertion in a capture configuration. A full renderer ring counts
the drop and leaves that site eligible on a later call after capacity returns.
Concurrent same-site callers make one bounded claim attempt; configuration
changes invalidate old claims even when a session ID is reused. This sampling
is per renderer process and native binding site, not per JavaScript call site,
document, or navigation. Renderer admission does not confirm downstream queue,
broker, or evidence-store delivery and does not guarantee complete coverage.
Lower-level Canvas, WebGL, and Web
Audio hooks cover selected internal Blink paths; generator exclusions prevent
double counting where those hooks overlap. The fingerprint category-mask bits
are `1`, `2`, `4`, `8`, `16`, `32`, `64`, and `2048`; calls already disabled or
expired at the sink return before sequence assignment. Transport admission
rechecks the generation, session, category, and expiration before ring insertion.

The V8 Math allowlist follows the cross-engine functions exercised by
[CreepJS](https://github.com/abrahamjuliot/creepjs): `acos`, `acosh`, `asin`,
`asinh`, `atan`, `atan2`, `atanh`, `cbrt`, `cos`, `cosh`, `exp`, `expm1`,
`hypot`, `log`, `log1p`, `log10`, `pow`, `sin`, `sinh`, `sqrt`, `tan`, and
`tanh`. Origin Trace observes these named operations at their V8 builtin entry
points. It does not attempt to trace every JavaScript function or arithmetic
operator, which would add prohibitive volume and change the workload being
measured.

Canvas drawing metadata does not contain text, pixel data, or drawing
arguments. When `--reb-capture-canvas-images` is explicitly present for an
authorized session, the renderer may also submit the complete data URL returned
by `HTMLCanvasElement.toDataURL()`. That output is marked sensitive, linked to
the exact readback event, kept at any size, and sent through the separate
artifact channel. It is disabled by default and never enters the renderer event
ring.

Native network records keep the v1 host-only start payload. Each admitted
request also gets a `request_body` summary record (length, normalized content
type, SHA-256, kind and capture state). When `--reb-capture-request-content` is
explicitly present, the browser also records the raw path and query as
`request_target` children, and retains targets past their 116-byte prefix and
every body whole through the artifact channel, at any length. Patch `0019` hands bodies with file, blob or stream
parts to the overlay reader, which reads them off the UI sequence; a stream
part's getter is replaced by one that forwards every byte unchanged. See
[Native network v2](../../../protocol/native-network-v2.md) and
[v3](../../../protocol/native-network-v3.md#request-body-reads). Content
sessions also record request and response header blocks per hop
([Native network v3](../../../protocol/native-network-v3.md)): patch `0018`
names each admitted request for the network service's raw header notifications
and keeps the network's response headers before Brave's rewrite, and Chromium
patch `0025` forwards those notifications, with their sent and received cookie
lists, to the overlay. Chromium patch `0058` gives the early-hints preload
factory, which Chromium builds without a DevTools observer, an agentless one
while a content session with the Network category is current, so preloads
report their sent headers and cookies too; no DevTools agent ever sees a
preload. Not built, on purpose, because an observer there would change what
DevTools reports (`hasExtraInfo` with no ExtraInfo event): shared-worker
subresources, worker and service-worker main scripts and update checks, and
browser-initiated prefetches. Also not built: downloads (they share the
browser-process factory with all browser traffic), service-worker scripts
fetched through a header client, and value digests for `document.cookie`
reads (names only); the
[contract](../../../protocol/native-network-v3.md#network-service-binding-at-the-pinned-chromium)
gives each reason, and such a request says why on its Headers tab. Chromium patch `0028` records
`document.cookie` and Cookie Store API calls in the renderer for the same
sessions, naming each cookie a read returns.
Renderer events use a bounded shared-memory queue with Mojo lifecycle control
and coalesced wake-ups. A wake-up leaves on the renderer's IO thread, so the
browser drains the queue while a long synchronous script still holds the main
thread. The browser process
authenticates to the event broker with a session identifier and a mode-0600
token file, then sends exact fixed-size records over a Unix socket. A
browser-process queue keeps those socket writes off the capture paths: an
8,192-record lock-free ring and, behind it, a spill for a burst the broker
cannot take as fast as renderers produce it. The spill is mapped only while
a burst outruns the writer and unmapped once sent. It keeps each thread's
records in order and is bounded at 1 GiB of 160 KiB chunks, about 6.5 million
records, so a stalled broker cannot take the browser's memory with it: a record
past the bound is a counted transport gap. Earlier browsers stopped it at
256 MiB, about 800,000 records. The renderer queue holds 8,192 records. Full queues still drop rather than block
the renderer; a dropped gap report carries the number of source records it
represents into the next queue's drop counter. Queue-wide gap reports remain
unattributed because both queues can mix tabs and frames. Sequence discontinuities
and queue-drop reports may describe the same missing records and must not be
added together.

A broker connection that is lost, or a quit that cannot send everything, no
longer ends with one log line. The browser counts what it did not deliver, by
where it was held (the ring, the spill, the batch the writer was sending, and
what arrived after the writer ended), and writes one `REB_TRANSPORT_LOSS` line
to its log with those counts, and with the drops the broker had already been
told of and the gap records that told it, so the line adds up; the launcher reads it into the live session's end
cause. A clean quit writes `REB_TRANSPORT_FLUSH` with what it sent. Patch
`0025-flush-native-capture-at-quit` calls
`NativeProbeSocketClient::FlushAtQuit()` as the last statement of
`ChromeBrowserMainParts::PreShutdown()`, which runs on the main thread after the
run loop stops and before the browser's threads are shut down. SIGTERM, which
is how a live session ends its browser, never gets there: Chromium answers it
with `chrome::SessionEnding()`, which first ends every page process it can and
then the browser process inside that function.
`0031-end-the-capture-before-the-page-processes` therefore calls the same flush
before it, in Brave's own copy of that function (`0028` called it after
`EndSession()`, when the page processes were gone). The flush first asks each page
process of the session that still holds counts or reasons for them and waits up
to 250 ms
([the last counts](../../../protocol/native-stream-end-v1.md#the-last-counts)),
then stops the session, which closes and drains every page process's queue and
writes each stream's end record, then sends the ring and the spill, writes the
browser stream's end record and closes the connection. It waits at most three
seconds in all, by polling, because the main thread must not block on a lock or
an event there; no page thread ever waits for it. A closed tab, a page left for
another site, a quit from the menu and Ctrl-C end page processes one by one
before any flush: Chromium patch
`0082-say-when-a-page-process-is-about-to-end` adds
`RenderProcessHostObserver::RenderProcessWillEnd`, which `RenderProcessHostImpl`
calls right before it terminates or lets go of a live process, and
`NativeProbeSession` asks that one process there. It waits at most 100 ms for a
process and 250 ms in one second for all, and not at all for one that holds
nothing. A session that reaches its
deadline while the browser keeps running ends the same way: `NativeProbeSession::StartSession` arms
a delayed task on the browser sequence (`common/native_session_expiry.h`) that
stops the session with reason `session_expired`, so every stream's end record is
written before the broker stops waiting for them. The end records and the numbers
they carry are in
[`protocol/native-stream-end-v1.md`](../../../protocol/native-stream-end-v1.md).
Only a Brave build can show that hook's timing and thread rules; the host
checks compile the same code against stand-ins.

Native quiet mode is an explicit launch-time option. Its V8 patch adds a
disabled-by-default V8 flag that returns from the shared debugger-statement
runtime handler before Inspector pause handling. Because compiled `debugger;`
statements from normal scripts, `eval`, functions, frames, and workers all use
that V8 handler, the rule does not depend on source rewriting or CDP. The live
launcher also omits the remote-debugging endpoint in this mode. Ordinary V8
behavior remains unchanged unless the session passes
`--js-flags=--reb-ignore-debugger-statements`.
For inspector-detecting JavaScript VMs, launch with
`REB_NATIVE_QUIET_MODE=1` and authorize the VM category. This path does not
start the V8 debug agent, enable `Runtime` or `Debugger`, or call
`Debug::SetBreakPoint`. It therefore avoids the `Runtime.enable` signal watched
by obfuscator.io `vmDebugProtection.inspectorDetection`.

Embedder-requested debugger pauses retain V8's agent break reason. This lets
other attached inspector sessions recognize an XHR/fetch or DOM breakpoint
owned by a peer, rather than failing V8's debug assertion because they have no
local break details. The V8 patch includes
`debugger/reb-break-program-multiple-sessions` for the inspector test harness.
It changes pause attribution only; it does not suppress breakpoints or alter
capture policy.

When the Artifact category is authorized, the browser process recognizes
JavaScript and WebAssembly responses, preserves the observed source URL
(including credentials, queries and fragments) in local artifact metadata, and
asynchronously tees every response whole, holding only the bytes it has within
a shared 32 MiB in-flight pool, which is also the writer queue's only bound. The
original response pipe remains the page's source of bytes. The writer transfers
frames over an authenticated user-only socket. Brave emits `artifact_captured`
only after a durable receiver acknowledgment and emits
`artifact_capture_failed` for incomplete bodies, pool pressure, disconnects,
and receiver rejection, including the receiver's free-disk reserve. A receiver rejection keeps the
connection, and a failed connection is replaced within a bounded retry budget.
If the receiver stays unreachable, Brave emits one `artifact_channel_lost`
gap; later artifacts are not attempted.

The same category enables runtime-generated source capture. V8 reports every
script it compiles, including `eval` and `Function` text on pages with no CSP and
in workers, and every compile that failed or that CSP or Trusted Types refused,
with where the text came from (V8 patch `0027`, Chromium patch `0070`), as
described in [native compiled scripts](../../../protocol/native-compiled-scripts-v3.md).
V8 also reports the wire bytes of every WebAssembly module object it makes
and of every set of bytes it refuses or finds invalid, whether they came from
`WebAssembly.compile`, `WebAssembly.Module`, `WebAssembly.instantiate`,
`WebAssembly.validate`, streaming, an embedder compile, structured clone or a
code cache. Each load is a record; the renderer sends the bytes once and
names later loads of the same bytes `duplicate`.

Brave's Shields run code of their own in pages and refuse requests. Brave patch
`0029` holds a `NativeShieldsScope` while the cosmetic filter handler runs
script, so those compiles and their sources say `shields_injected`, and writes
`blocked_by_shields` on a request the ad-block check refused
([compiled scripts](../../../protocol/native-compiled-scripts-v3.md#code-shields-ran-version-4),
[network](../../../protocol/native-network-v3.md#what-shields-did)).
Renderer hooks perform one inactive atomic check, charge each module to the
renderer's 256 MiB artifact credit, and send bytes one way to the browser
process. The browser copies shared
memory before validation, preserves the bounded context URL, assigns the artifact ID,
and remains the only process that owns the authenticated artifact socket.

The VM category separately enables runtime-buffer snapshots for `ArrayBuffer`,
`Uint8Array`, `Uint16Array`, and `Uint32Array` constructor results. V8 invokes
an embedder callback after initialization; no JavaScript constructor or host
builtin is wrapped. Buffers of 32 bytes or more, of any size, are copied into
`bytecode_buffer` artifacts, with no limit on their number. A buffer and its
allocating script's source are charged to the renderer's 256 MiB artifact credit until the browser has
copied them out; one that the credit cannot take records
`runtime_typed_array_backlog`.

Each content of a script is one snapshot. When a script fills a buffer with bytes
its thread already sent for that script and document, the earlier snapshot stands
for it: nothing is recorded and no snapshot is spent. The comparison is by size
and SHA-256, over at most 256 MiB of content per renderer thread and
configuration; past that a repeat is sent again and spends a snapshot.

Runtime snapshots now carry exact allocating-script provenance. After the VM
capture gate, V8 exposes the innermost JavaScript frame's native script identity,
source and script URL without enabling Inspector. Source is copied once per
execution-context/script identity and configuration (at most 16 entries per
renderer sequence). The browser scopes that identity by renderer, execution
context and frame, assigns a `runtime_allocating_script` JavaScript artifact,
and writes its ID into the buffer's `parent_artifact_id`. No document-URL or
likely-VM guessing is involved. A missing source/URL or exhausted registry emits
an explicit capture failure. Network source artifacts remain independent.

The exact-script source and buffer share the existing bounded artifact queue;
a failed source transfer can therefore leave an unresolved parent. VM Lab keeps
that snapshot unjoined and describes runtime snapshot unavailability. This is
capture evidence, not a guarantee that every allocation or script was retained.

Native generated artifacts still report unknown navigation ID `0`; this change
adds no browser navigation-identity provider. The allocating source and buffer
share that value. Execution-context tokens change on document replacement and
are part of both renderer cache and browser registry keys, preventing a reused
V8 script ID or frame token from selecting a previous document's source. Offline
nonzero-navigation mismatch tests verify the workspace join contract, not a
live navigation-ID producer.

### Runtime byte-buffer admission

The renderer keeps a buffer only when its exact allocating script has a trusted
captured `candidate`/`likely-vm` observation, is captured eval/Function source, or
has a static dispatch-loop observation and the buffer is at least 256 bytes.
The independent 32-byte floor, the snapshot caps, and VM opt-in remain.
Rejected unrelated allocations do not consume the cap. Their
`runtime_buffer_no_vm_signal` reason is coalesced once per configuration/thread;
a full event ring does not mark the reason sent, so later rejections can retry. Source metadata drops
credentials, query strings and fragments. Only hierarchical HTTP, HTTPS and
owned-fixture URLs are kept as names. A page can give its script any other
name, through `//# sourceURL=` or a `data:` or `blob:` URL. That text is never
stored: the buffer is named `script://` and the script's ID, as one from a script
with no name is. The browser's own scripts (`chrome:`, `chrome-untrusted:`,
`chrome-search:`, `chrome-error:`, `brave:`, `devtools:` and V8's) and
extension scripts are not page evidence and produce
`allocating_script_url_unavailable`. No case is a document-URL guess.

`RegisterRuntimeScriptObservation` is a bounded (64 entries), thread-local native
integration seam keyed by configuration generation, execution context and V8
script ID. Callers must retain the observation-time generation and register only
trusted detector outputs for that exact captured source. A URL or a large buffer
is never classification evidence. Stale observations and context mismatches fail
closed. Native V8 eval/Function provenance remains a keep-list row. When the
allocating script's source is copied, the renderer classifies that source on
the same thread before the keep-list read: a non-executing scan of at most
256 KiB and 256 functions, using the offline detector's structural weights
(dispatch-loop 20, instruction pointer 20, indexed bytecode 20, state 15,
handlers 15, exit 5). Only the winning function region sets flags. A dispatch
loop scores 20, so it is a candidate and is admitted from 32 bytes; likely-VM
still requires that same region to contain the dispatch loop, at least 60
points, and at least 3 rule families. The URL and the buffer length are not
classification evidence. An unterminated function in a fully visible source,
or more than 256 functions, fails closed. Source past the 256 KiB prefix is
not classified. Anti-bot lexical rules stay offline and do not admit buffers.
The scanner uses bounded spans and fixed arrays over one checked allocation;
token lengths come from string views, including `instructionPointer`. Allocation
failure still declines classification. The registration API is not page-facing.

The forward masking lexer retains operand and delimiter context while removing
comments, quoted/template strings and regex literals. This distinguishes division
after a literal or function expression from a regex after an operator, control
condition or statement block. It is still a bounded heuristic, not a JavaScript
parser; template interpolation is not classified independently.

Each allocating script is converted and scanned once per configuration and
renderer thread, a failed conversion or scan included, and its answer is kept.
There is no scan budget: the work is at most the first 256 KiB of each script the
page itself compiled. The table holds 512 Ki scripts, about 32 MiB.
Each prefix is at most 256 KiB. Prefix conversion uses the constant-time UTF-16
length and V8's processed-character count rather than a full-source UTF-8 length
walk; truncation stays explicit even at a multibyte boundary. The table is
reset on configuration replacement, even for the same
session ID. A script past a full table reports
`runtime_script_classification_limit`; unavailable classification reports
`runtime_script_classification_unavailable`, never a false no-VM conclusion.
These omissions are separately coalesced and retried after ring rejection.
Rejected creator metadata produces no runtime
artifact and is not remembered as sent, nor is its script's source.
What a thread remembers belongs to one configuration generation and is dropped
with it, so a stale capture cannot speak for a replacement configuration.
Generation checks reject stale work at admission boundaries, including after
emitter callbacks; they do not wait for already-admitted in-flight transfers.

### Runtime buffer task-checkpoint timing

Runtime constructors now enqueue safe V8 object/source/context handles instead
of copying zero-filled allocation bytes. A posted native task samples eligible
buffers after the current JavaScript turn, including synchronous indexed stores,
`set`, `fill` and DataView writes. The event is named
`runtime_typed_array_task_checkpoint_snapshot`: this is a bounded checkpoint,
**not proof initialization finished**. Later-task initialization may occur after
it, and no arbitrary write/guest tracing or page API wrappers are installed.
The allocator identity is captured at allocation and survives writes by another
script. The currently executing mutator never becomes the source parent.

Waiting entries have no count limit (Chromium `0076`). They are bounded by what
they keep alive: the whole buffer behind each view and each allocating script's
text, each once however many entries share it, plus 1 KiB an entry so a flood of
tiny buffers is bounded too. The bound is 256 MiB, the renderer's artifact
credit, because what the checkpoint copies out is charged there. As with the
credit, an empty queue takes one buffer of any size. A refused entry names
`runtime_buffer_checkpoint_limit`. Typed views one script makes of the same
bytes of one buffer are one entry: they are read at the same checkpoint with no
script in between, so a second copy could only repeat the first.

Neither a page process nor a session limits how many snapshots it sends. A
script's repeats of one content are one snapshot: each renderer thread remembers
a digest of what it sent in one configuration, up to 256 Ki of them, and past
that sends a repeat again. The browser remembers each allocating script whose
source it stored until the configuration ends. A burst larger than the browser's
in-flight pool waits there, charged to the renderer's artifact credit, until the
writer makes room.

Growing a Wasm memory moves its bytes to a new buffer and empties every view of
the old one. A QuickJS debug build grows nine times in its first task and makes
three captured views each time, so 24 of those 27 views are dead before the
checkpoint. When an entry does not fit, entries whose buffer was emptied give
their charge back, so dead views cannot keep out a view of the final memory.
That walk runs at the first refusal and then once for as many refusals as there
are entries, so a full queue costs each refusal a constant amount. An
emptied entry names `runtime_buffer_wasm_memory_grown`, or
`runtime_buffer_detached` when page code transferred or detached the buffer.

Disable, expiry or generation changes stop the drain before retained handle
access or byte copying. Context destruction, detach, shared/resizable backing,
and changed lengths fail closed at the checkpoint with named omissions. Isolate
teardown releases V8 globals before disposal; a surviving weak posted task sees
a null isolate. A missing task/checkpoint before teardown is explicitly
`runtime_buffer_checkpoint_unavailable`. No persisted allocation bytes are
claimed for that case. VM-off retains no handles and performs no byte copy.

The compiled component test exercises the actual bounded native queue and sink
with an owned buffer, allocator A/mutator B, session changes, detach rejection
and teardown. `tests/fixtures/runtime-buffer-checkpoint.html` is the owned browser
runtime regression for indexed/set/DataView initialization and cross-script
identity. It requires a rebuilt patched browser; component tests and pinned
patch applicability do not substitute for running that fixture in Chromium.

For a one-file patch compatibility repair in a recorded initialized checkout,
use the guarded `advance-patch` procedure in
[the integrated build guide](../../../docs/development/integrated-brave-build.md).
It preflights the complete old/new ordered stack and preserves source receipts,
backups and real index entries; do not hand-edit the generated checkout. The
runtime buffer callback obtains its isolate from Blink's execution context,
which is supported at the pinned V8 revision; a missing context emits the
existing omission reason.

## Request initiator stacks

`REB_NATIVE_REQUEST_STACKS=1`, or `--js-flags=--reb-request-stacks`, records
the JavaScript and Wasm stack and `await` chain each document request started
from. The packaged app turns it on when Network and Artifact are captured.
`patches/v8/0015-capture-native-request-stacks.patch` adds the walker and
`patches/chromium/0029-record-request-initiator-stacks.patch` the Blink
provider, the loader call and the Console request watch hook. Chromium `0034`
records script navigations and async task callers through
`renderer/native_request_stack_blink.h`: the async task probes, task
attribution at top-level callbacks, `BeginNavigation`, form scheduling and the
browser navigation link; V8 `0017` bounds scheduling-time walks to 256 frames.
Chromium `0046` walks on dedicated, shared and service worker threads too:
V8 initialization names the main thread's isolate and `WorkerThread` each
worker's when its global scope starts, with or without the flag (two
thread-local stores, nothing allocated under `WorkerThread::lock_`); a
thread's tables and V8 frame buffer come from its first walk or message
receipt while capture is active, every worker its own, and are freed at
shutdown.
Chromium `0047` carries a task origin beside `sender_stack_trace_id` in
`CloneableMessage` (mojom, both struct variants and their traits, and
`ShallowClone` for the browser's `BroadcastChannel` relay), bounds it to 1,544
bytes before it is read, and links `MessagePort`, `BroadcastChannel` and
dedicated worker message handlers to it. `REB_NATIVE_PROMISE_STACKS=1` adds
`--reb-promise-stacks`: V8 `0021` reports promise registrations to a REB
delegate beside the inspector's (null removes it), and Chromium `0048`
installs it on every isolate.
See [Native network v3](../../../protocol/native-network-v3.md).

## WebSockets

Every WebSocket a page or a worker opens is recorded while the Network category
is on, with its messages when Artifact is on too
([native WebSocket records](../../../protocol/native-websocket-v1.md)). Three
places work together:

- Chromium `0077` gives `NetworkContext::CreateWebSocket` an optional
  `WebSocketObserver`. The network service tells it the handshake's real headers
  and answer, a copy of every part of a message with where it went, both closes
  and the end in the order they have at the connection, the size of each message
  on the wire and the number of ping and pong frames. The connector tells it that
  the network service was asked at all. Every caller but the connector passes
  none, and then nothing is copied or counted and nothing waits.
- Chromium `0078` records in Blink that a script opened the connection, with its
  stack, or that the page's own rules refused it, and passes that record's
  number to `WebSocketConnectorImpl`. There
  `common/native_websocket_hook.h` offers the attempt to the session. It also
  tells the browser which service worker a connection belongs to, lets a script's
  own close, Blink's own failures and an end the page is told was not clean be
  told from the browser's side, and counts WebTransport sessions and WebRTC peer
  connections.
- Brave `0030` names Shields as the reason when its lists refuse a connection.

`browser/native_websocket_relay.cc` decides which attempts the session takes and
gives them their row. `browser/native_websocket_connection.cc` follows each one
it takes. The handshake passes through it, since only there a refusal in front of
the network service is seen. From then on the page and the network service have
each other, with the pipes they have without a session, and it hears the
network service's report. A recorder without room is waited for by the network
service alone, once 1 MiB is on the way
([why](../../../protocol/native-websocket-v1.md#where-it-is-watched)).
When the capture stops, each connection first hands over what it still holds.
`browser/native_websocket_capture.cc` writes the records and the
message log. With no capture the hook is one atomic load, and connections never
pass through any of this. All three run in `make native-artifact-capture-check`,
over Mojo in memory between a page and a network service of the test's own.
`websocket_equal_test.h` plays each connection once without a session and once
with one, and compares the log with what passed. What Blink, the connector and
the network service themselves do needs a browser.

## Debugger observations

The Console `watch` command arms the Phase 1 hooks for one document.
Chromium `0030` to `0032` add the listener, timer, CSP, rejection and DOM
mutation call sites through `renderer/native_debugger_observation_blink.h`;
`0033` lists window listeners for the Console; V8 `0016` adds the throw
observer the Console installs only while exceptions are watched. Each hook
costs one relaxed load while disarmed. See
[native debugger observation v1](../../../protocol/native-debugger-observation-v1.md).

## Stream end records (contract only)

A stored session can say whether it is complete only if the browser reports,
for each span of each event stream it numbered, the first and last sequence
number it issued and how many of those numbers stand for events that never
reached the broker. The record is `capture_stream_end` (type 54, category
`runtime`, a 64-byte payload), written when a span ends: by the producer at a
clean stop, or by the browser process for a renderer that exited, from the
renderer's shared memory, with `stream_process_id` naming that renderer. The
layout, the exact ledger
`issued = stored + queue_drops + burned + refused + unpublished + excluded`,
where `excluded_events` (bytes 12 to 16) counts the numbers the browser left out
on purpose by a session rule, which only the browser counts and never the page,
and the six reasons (including `stalled`, which a later record restates, and `reconfigured`,
which ends a span of a stream that may go on) are in
[capture completeness v1](../../../protocol/capture-completeness-v1.md). A
writer and this tree's tests decode the same fixed bytes,
[`capture-stream-end-v1.vectors.json`](../../../protocol/capture-stream-end-v1.vectors.json).
The overlay that writes the record is not part of this tree yet. Until it is, a
session from this browser reads `incomplete` with `browser_end_missing`, which
is true. Each request body the browser reads burns one sequence number in
builds through v0.6.0; a writer reports those in `burned_sequences`, and the
verdict then says the store cannot show those numbers were not events
(`burned_numbers_unverified`) instead of reading complete.

## Pausing debugger (experiment)

These sources merged by maintainer decision without `make brave-probe-check`.
The v0.6.0 Brave was the first build to compile them, and the whole path ran
live against it on 2026-12-13 (the contract's
[Live verification](../../../protocol/native-debugger-pause-v1.md#live-verification)).
In this repository `make native-debugger-pause-compile` compiles the overlay
against working stand-ins of the pinned types and runs the real host, agent and
session over the debugger's socket, with pages that stop, reload, close and end.
`make native-console-session-check` does the same for the browser half of the
Console. Neither has V8 or a real navigation. The `BUILD.gn` entries are
unconditional, so a compile error in them fails every Brave build from these
inputs whether or not the experiment is on. What is still owed is listed under
Acceptance still required in
[native debugger v1](../../../docs/product/native-debugger-v1.md#acceptance-still-required).

`--reb-native-debugger=<socket path>` makes the browser open one private
command socket and lets a renderer create the pausing debugger.
`scripts/run-live-session.sh` passes it, with a socket in a fresh 0700
directory, only for a session started with the "Pausing debugger
(experiment)" option (`REB_NATIVE_DEBUGGER=1`), and gives the backend the
same path with `--native-debugger-socket`. Without it the renderer creates no
agent and no inspector session. This experiment adds no probe to a hot path:
V8's own breakpoint machinery does the pausing, so the only cost when the
switch is absent is one command-line check per frame.

`--reb-complete-recording` is the browser half of complete recording (see
[the component README](overlay/components/reverse_engineering_browser/README.md)).
`scripts/run-live-session.sh` passes it only for a session started with the
"Complete recording (experiment)" option (`REB_COMPLETE_RECORDING=1`), and only
after it finds the name `reb-recorder-socket` in the browser code it is about
to start: the framework in a release build, `libchrome_dll.dylib` in a
component build. That is the recorder's own switch. A Brave built before the
recorder can already know `--reb-complete-recording`, and Chromium ignores a
switch it does not know, so either would start a session that claims a
recording it cannot make; the launcher refuses instead and says a newer build
is needed.

Chromium patch `0075-open-only-the-sessions-page` keeps the tabs of an earlier
session out of this one. Brave restores the last session by default, so the
profile that agent sessions share opened with the tabs of all earlier sessions
(79 on one Mac), and selecting one, or closing the tab beside it, loaded that
page into the running session. The restore also waits in a nested run loop at
startup, and after a browser that had crashed that loop slept for 15 to 30
seconds before the first page opened. A browser started with `--reb-session-id`
now opens the URL it was given and no more.

`browser/native_debugger_pause_host.cc` serves the socket and routes each
command to the one authorized document, and holds two deadlines the renderer
cannot time for itself: the 60 second lease over a pause, started from the
renderer's own notification that the page stopped, and the five minute idle
limit on an authorization no command has touched.
`renderer/native_debugger_pause_agent.cc` binds its receiver on the renderer
IO thread while the page runs and hands each command to the local root's
`InspectorTaskRunner`; `renderer/native_debugger_pause_session.cc` owns the
in-process inspector session, turns this contract's commands into inspector
protocol messages that never leave the renderer, and emits event types 66 to
69 through the same walk the phase 1 observations use.

Chromium `0050` adds the public entry points this needs:
`WebNativeDebugger::Attach`, which installs upstream's own nested pause loop
when no DevTools session has, and `WebNativeDebugger::Poster`, which exposes
the local root's unpausable task runner. The XHR, event listener, DOM and CSP
breakpoints are not here: an inspector session does not dispatch Blink's
DOMDebugger domain, and phase 1 records all four without pausing. See
[native debugger pause v1](../../../protocol/native-debugger-pause-v1.md).

A stopped page runs none of its listeners, so it has to be let go before it is
replaced or closed. Brave patch `0033-let-a-stopped-page-go-before-a-commit` adds
`browser/native_debugger_leave.cc` to every navigation that is about to commit: a
commit deferring condition for one with a response and a navigation throttle for
one without. Chromium patch `0084-let-a-stopped-page-say-its-goodbyes` tells the
debugger's host when a tab asks its page to close, and has Blink tell the
renderer's session before a document unloads, for a stop that the browser could
not end in time. Without `--reb-native-debugger` no condition or throttle is made,
and the other two find nobody to tell. The order this gives is in
[What a stopped page still does](../../../protocol/native-debugger-pause-v1.md#what-a-stopped-page-still-does).

## Native Wasm dispatch (opt-in)

Rebuilt browsers can record physical `br_table` operands with
`REB_NATIVE_WASM_DISPATCH=1` through the native launcher, or manually with
`--js-flags=--reb-wasm-br-table-dispatch`. This is Liftoff-only instrumentation
in document contexts, not arbitrary interpreter guest-PC recovery. A worker,
worklet, jitless, or TurboFan execution is a named scope gap rather than a
missing sample. The scope-gap V8 patch is
`patches/v8/0014-report-wasm-dispatch-scope-gaps.patch`, replayed after
`0013`. Chromium `0017` names the worker or worklet before a selector or slot
is copied; `0022` adds the direct-caller arguments on the document observation;
`0024` installs the jitless and left-Liftoff callback after `0023`. See
[wire contract and verification limits](../../../protocol/native-wasm-dispatch-v1.md).

V8 patch `0037` lets the generated code skip an execution that the renderer sink
would only count. V8 patch `0041` gives each instruction the memory of its own
skip, lets workers, worklets and an idle browser skip too, and counts host calls
in generated code instead of calling the runtime at every function entry and
return. The sink decides (`SkipNativeWasmSite`, `SkipNativeWasmScope`), and
`native_probe_transport.cc` gives it V8's windows, counters and host-call numbers
and the IO-thread timers. Chromium patch
`0074-follow-wasm-host-calls-by-v8s-number` removes the entry and return
callbacks of `0023` and starts the five-second wait at the first sample. See
[the cost of an execution that is not kept](../../../protocol/native-wasm-dispatch-v1.md#cost-of-an-execution-that-is-not-kept).

`call_indirect` and `return_call_indirect` dispatch has a separate opt-in:
`REB_NATIVE_WASM_CALL_INDIRECT=1`, or `--js-flags=--reb-wasm-call-indirect-dispatch`.
Each record names the table slot and, when the entry is a function of the same
module, the callee it was about to run; arguments and memory are never read.
It has its own 16-record budget and shares the module artifact and transport.
A session can also restrict either budget by module digest, function index,
and a per-function or per-call-site maximum, and
`reset_wasm_sample_budgets` restarts both sample indexes without a new
configuration. Those controls do not raise the global 16. A sample refused by
any of those budgets, including the 16-record stream cap, keeps a compact
overflow identity, up to a ring, and then a count. The stream stays enabled
past that cap so later executions can be named; reset publishes the pending
count and starts the ring again. A rebuilt Brave is required before a live
session emits those records or honors the policy. See
[overflow identities](../../../protocol/native-wasm-dispatch-v1.md#overflow-identities)
and [call_indirect observations](../../../protocol/native-wasm-dispatch-v1.md#call_indirect-observations).

A trap after an instrumented instruction, and a call that is still inside
after five seconds, are `wasm_execution_outcome` records on that same host
call. The deadline does not trap. On the main isolate the renderer forces
the next Wasm stack check with `v8::Isolate::RequestInterrupt`, which does
not terminate the isolate. An in-process interrupt flushes the samples
already taken and returns the stuck call as a trap so a later call in the
document can run. Nothing in the browser process, the session socket, or
Origin Trace sends that interrupt: the renderer client pipe is bound to the
thread inside Wasm. While either dispatch flag is on, Liftoff also counts the
host call at function entry, ordinary return and tail call, in generated code
since V8 patch `0041`. Both need the same rebuilt browser as the dispatch flags.
Those changes are V8 patch `0013-record-wasm-execution-outcomes` and
Chromium patch `0023-record-wasm-execution-outcomes`.
See [execution outcomes](../../../protocol/native-wasm-dispatch-v1.md#execution-outcomes).

Guest-state capture additionally needs `REB_NATIVE_WASM_GUEST_ADAPTER`, which
makes the launcher add `--reb-wasm-guest-capture`. That flag compiles a call on
every Wasm function entry (frame identity) and numeric-local descriptors for
each `br_table`; without it, physical dispatch observation alone pays neither
cost. While capture is enabled, each guest activation also walks at most 128
Wasm frames once, at its first selected dispatch, to name its parent
activation and exact outer dispatch. A version 2 adapter configures up to
eight dispatcher functions under one shared sample budget, so an inner
interpreter at one site links to its outer handler at another; the walk then
treats an untracked frame of any configured dispatcher as a possible parent.
See [native guest observations](../../../protocol/native-wasm-guest-v1.md).
All CDP capture/transport functionality has been removed from the companion.

## Native JavaScript dispatch (opt-in)

Rebuilt browsers can record live dispatch at up to 256 static interpreter-candidate
JavaScript sites (`switch`, `t[k](...)`, the read `t[k]` that picks a handler
called elsewhere, and the first test of an if ladder) named in an analyzer-written site
file. Launch with `REB_NATIVE_JS_DISPATCH_SITES=/absolute/path/sites.json`; the
launcher adds `--js-flags=--reb-js-dispatch-capture` and
`--reb-js-dispatch-sites=<path>`, and the session requires the VM category. The
browser validates the canonical file once per session, refuses a changed file
until restart, and sends the renderer fixed 44-byte site records. Chromium patch
`0020` installs the V8 callbacks and patch `0073` installs them in every
isolate, so that dedicated, shared and service workers and worklets are armed
from the same file; `renderer/native_js_dispatch_blink.h` names them. No browser
has been built with patch `0073` yet and no worker kind has been observed, so
this is what the code is written to do
([contract](../../../protocol/native-js-dispatch-v1.md#workers)). Every dispatch
is recorded through the ordinary renderer ring with its site's ordinal on its
thread, and every refusal is a coalesced `gap`. A site that was compiled before
the configuration arrived leaves its gap when it arrives, also in an isolate
that compiles nothing more (V8 patch `0047`). V8 patch
`0023` and Chromium patch `0066` removed the earlier 8-site limit and the 256
and 64 sample budgets. V8 patch `0034` added the read and the if ladder; the
`test-reb-js-dispatch-reads` cctests check both against small guest programs in
the native V8 CI jobs. The launcher recognises a browser with that patch by the
shape names in its site-file error message, and gives an earlier browser only
the sites it can read. The realm names in the same message tell it whether the
browser records workers; when they are missing it says so in the launch output
and the session summary.

The V8 flag sends only a script that an armed site names through the capture
compile path (no code cache, no compilation cache, a recompile on the isolate's own thread of a
streamed result and eager source positions) and never optimizes an armed
function. Every other script keeps its caches and streaming, so the cost falls
on the tracked scripts. See the
[wire contract and limits](../../../protocol/native-js-dispatch-v1.md) and the
[design review](../../../docs/product/native-js-dispatch-v1.md).
`./tools/check-native-probe-admission.sh` covers the renderer ordinals, expiry
and gaps, per thread, and runs the worker naming header against a stand-in
ExecutionContext; `native_js_dispatch_sites_unittests` covers the site-file parser and
needs the pinned Chromium build.

## Native recording stream (opt-in, in progress)

V8 patch `0028` adds `--js-flags=--reb-recording`, off by default, and
`include/v8-native-recording.h`. With it, every isolate owns one ordered stream
of 64-bit words from its creation on. Until an embedder installs a sink the
words stay in renderer memory, up to 64 MiB, so nothing that ran earlier is
missing. Generated code appends through three `IsolateData` fields near the root
register. See the
[stream, ring and file contract](../../../protocol/native-recording-stream-v1.md).
The ring a sink writes to is one header, `common/native_recording_ring.h`,
which the [recorder service](../../../services/recorder/README.md) compiles as
well, so that the layout has a single definition;
`common/native_recording_protocol.h` is its control connection.
The `test-reb-recording` cctests run in the native V8 CI job.

V8 patch `0029` records JavaScript control flow into that stream. With
`--reb-recording`, V8 runs only Ignition, flushes no bytecode, collects source
positions eagerly and compiles on the main thread from no code cache, and every
function starts with a `TraceEnter` bytecode that numbers it on its first run
and appends its entry, its bytecode and the table to read it. The conditional
jumps, `JumpLoop`, both switch bytecodes, `Return` and `SuspendGenerator` have
traced twin handlers that an isolate swaps into its own dispatch table only
while recording: the stock table and the stock bytecode are untouched, and a
normal isolate allocates nothing. The two that leave a frame append a 0 as the
last thing before they do, so that every frame leaves one word, which is how the
caller of an entry is always the frame on top of a reader's stack. The unwinder
appends `js_unwind` and `js_catch`, and the funnels that
start work (embedder calls, microtasks, finalization cleanup, inspector
evaluation, interrupt callbacks) append `task_begin` and `task_end`. The
`test-reb-js-recording` cctests decode the stream of a broad corpus and of
generated programs and compare it with the calls the programs really made and
with V8's own block coverage counters; they also print the recording overhead
and bytes per executed bytecode. They count the arms of each jump and switch
bytecode at each operand scale and fail unless every one that JavaScript can
reach sees both, run the decoder over programs that put a mark in every arm,
over JavaScript entered from Wasm and from a host function above a Wasm frame,
over a debugger that stops at every location and with a `DebugBreak` on every
jump, and over a hundred thousand functions from one eval. Code that a
snapshot made without the flag holds has no `TraceEnter`: it is dropped when
the snapshot loads and compiles again with one, and a function met without it
anyway puts a `js_uncovered` record in the stream, which clears the JavaScript
coverage bit, instead of stopping the page. The patch has no per-architecture
code, and CI runs these tests on x64 and on the arm64 simulator.

With `REB_JS_STREAM_DIR` set, each decoded run also writes what another reader
needs to take the same stream apart: `<name>/streams/1/<n>.rebr` (the stream as
chunk files, as the contract's stored layout), `<name>/marks.txt` (what
`mark()` was called with, one number per line) and `<name>/scripts/<id>.js`.
The stream carries its own bytecode table and function code, so nothing else
registers them, and the text, the name and the origin offsets of every script as
well (`js_script`, so a browser process that dies keeps the sources it ran, and a
reader can work out the line and column V8 shows in `Error.stack`): the
`scripts/<id>.js` files are V8's own copies, there to compare with the
stream's. The test writes them from the UTF-16 units it read one at a time,
so a NUL stays a NUL and a lone surrogate is U+FFFD (a conversion to a C++
string would have turned the NUL into a space). V8 appends no `stream_end` of its own accord (the embedder does, when
it lets go of an isolate), so a dump ends with the one the test appends as the
embedder, reason 1, before the file is written. Without the variable nothing is
written.

V8 patch `0031` records the outside inputs of that stream: with
`--reb-recording` every call of page code into the browser, every call of the
browser into page code, what the browser writes into the page's objects and
queues for it, V8's questions to the browser and the machine's answers
(`host_call`, `host_enter`, `host_write` and the other kinds `0x30` to `0x3d`).
Coverage bit 2, the value 4 (`kCoversHostInputs`), is set only when TurboFan,
Maglev and the fast API calls are off. The `test-reb-host-inputs` cctests run
in the native V8 CI job and replay recorded runs from their streams. With
`REB_JS_STREAM_DIR` set, each of them that runs programs through a recording
isolate also leaves its stream and the scripts it ran as `host-inputs-<test>/`
in the layout above (no `mark()` is called there, so `marks.txt` is empty), so
that the job that reads every recording back with the backend's reader reads the
outside input records too. A test that does not leave one says why in its
source: it records nothing, makes isolates it does not keep, or holds a loss on
purpose. Those isolates turn the baseline compilers, bytecode flushing and lazy
source positions off, as the `test-reb-js-recording` runs do, so that their
stream claims JavaScript coverage. The job also compiles the one object that has an ICU branch with ICU on, and runs
`tools/check-native-api-classification.py`, which fails on a public V8 class
that is not classified, on a method overload that is neither recorded,
unobservable by page code nor a new object, and on an `Isolate` callback whose
invoking function does not record it or run it on the embedder's side. Each hook
is looked for in the body of its own function. Chromium patch `0071` labels the browser's tasks,
events and promise settlements so a reader can tell what the browser was doing
(`host_label`); it changes nothing the page sees. Its overlay header
`native_host_label.h` is the only browser-side code, and the native V8 job
compiles it against the patched public V8 header with
`-Wunsafe-buffer-usage` as an error (`tools/check-native-host-label.py`), since
no Chromium build runs in CI.

V8 patch `0032` changes nothing that V8 records: it holds test programs only.
`test-reb-dispatch.cc` records twenty small programs: nineteen interpreters of
one guest program, one per way of picking the next handler (a `switch`, a table
of functions, handlers that return the next one, `if` ladders, glued handlers, a
Wasm `br_table`, a Wasm `call_indirect`, handlers that leave their work to
another function with a tail call, and others), and one that is no interpreter. An executor in C++ runs the same guest program and
leaves the numbers it ran, in order, in `dispatch.txt` beside each stream. The
job that reads the recordings back must find the dispatcher and that exact order
from the stream alone.

V8 patch `0033` adds only tests, `test-reb-replay-values`: they replay the
recording of a small guest VM in JavaScript or Wasm and read its state at every
dispatch through V8's debug interface, while the replay writes the same stream
again. See [reading values from a replay](../../../docs/product/value-replay-v1.md).

V8 patch `0035` adds only cctests (`test-reb-light-recording`). They ask whether
the outside inputs can be recorded without the control-flow words while
Sparkplug, Maglev and TurboFan run, so that a later replay adds the rest. Each
program runs at each tier, its inputs are compared with the interpreter's, and
the light stream is replayed with and without flow words. The tests start the
recorder by hand; no flag, launcher option or reader knows such a recording. The
job log holds the answers on the lines that begin with `REB_LIGHT_`: which input
escapes at which tier, the replays and the cost.

V8 patch `0036` adds only tests, `test-reb-replay-globals`: they replay a page that
looks at its whole global on a global built from a dump of
[`tools/global-shape`](../../../tools/global-shape/walk.js), whose walker the patch
holds a copy of. Change both together.

V8 patch `0038` makes that measurement a mode: `--js-flags=--reb-recording-inputs`,
off by default, records the outside inputs alone. `--reb-recording` beside it wins,
and its stream is unchanged. The light flag keeps every compiler, turns off fast
API calls alone, and ends V8's NoProfiling
protector when an isolate starts recording, because optimized code would
otherwise call the browser without passing the recorder. The stream opens with
version 2, so a reader of version 1 refuses it. It also holds each script's text and
the place in the page that made each host call, by which a replay can tell that it
took another path. See
[the light stream](../../../protocol/native-recording-stream-v1.md#the-light-stream).
The `RebLight*` cctests run the corpus of `0035` through the flag and print the
cost table; `RebLightFlagKeepsTheCompilersAndDropsTheFastCalls` checks which flags
it changes. The browser half needs no change: the launcher passes the same
switches in both modes and only the V8 flag differs.

V8 patch `0042` fixes three kinds of object that made every recording of a real
page incomplete. `0031` asked V8 whether an object's map was an API wrapper with
a call that tests the map object itself, so only objects with embedder fields or
an access check were named as host objects, and no Blink wrapper was. A
`v8::External` (Chromium's extension bindings keep one on every global) is a
host object too. A `WebAssembly.Module` or `Instance` is named by the number of
the module or instance record the stream already holds, or writes then. A light
recording names them only from patch `0044` on.
The patch needs no Chromium change. It applies whole on top of `0039`, whose
test files it extends. On a checkout that has the V8 patches up to `0037`,
`0038` or `0039`, apply its source part alone and rebuild, from the V8
repository (`src/v8` under Chromium):

```sh
git apply --include='src/*' <repository>/browser/integration/brave/patches/v8/0042-name-wrappers-as-host-objects.patch
```

V8 patch `0043` adds a test only. A recording's function numbers are operands of
the bytecode, so bytecode from a code cache would name functions by another
stream's numbers. V8 already writes no code cache while `--reb-recording` is set,
and refuses one written without it because the flags differ; the test holds both,
for a browser that is started without the launcher's `--v8-cache-options=none`.

V8 patch `0044` lets a light recording hold a page that compiles WebAssembly behind
a promise. Such a page gets its `Module` or `Instance` from the browser, and a light
stream could not say which one. It now opens with version 3 and names each by the
page's call that made it, with the module's SHA-256 and length. The bytes are in the
stream only when no call of the page made the module, as in a worker it was posted
to; for a streaming compilation they are in the records of the browser's calls into
it. It also records the `stack` of an error the browser makes, in both modes, which
no recording held. A complete recording is otherwise unchanged. See
[WebAssembly in a light stream](../../../protocol/native-recording-stream-v1.md#webassembly-in-a-light-stream).
`test-reb-light-wasm` holds the rules and prints what a large module costs on the
lines that begin with `REB_LIGHT_WASM_COST`. In the x64 job a module of 32 MiB took
139 ms longer to compile, which is the time of its one digest, and 200 crossings of
it 0.44 ms instead of 0.34 ms. The patch needs no Chromium change and applies on
top of `0043`.

V8 patch `0045` lets `reb-replay` play a light recording. The program feeds the
inputs, runs with every step recorded, and compares each outside input and the place
of each call with the recording. What it writes is a complete stream. See
[a light recording](../../../docs/product/replay-tool-v1.md#a-light-recording). In
the V8 of a browser it adds one hook to the asynchronous WebAssembly functions,
behind the pointer that only a replay sets. The tests of `0035` now leave each light
recording with a complete recording of the same run, for `tools/check-native-replays.py`
to compare. The patch needs no Chromium change and applies on top of `0044`.

V8 patch `0046` lets `reb-replay` play what
[pages of real sites](../../../docs/product/replay-tool-v1.md#pages-of-real-sites) do
and the pages before it did not: several windows in one thread, those of other sites
among them, `onclick` and the other handlers in attributes, `document.all`, modules
that `import()` others, the names on a window listed, iterators of browser objects
and objects of interfaces with no name on the global. In
the V8 of a browser it changes the recorder of outside inputs in two places, for
complete and light recordings alike. When a page gets an object of the browser's,
what the browser put on it before is recorded, such as the `data` of an `ImageData`,
and so is that an array was frozen, such as `navigator.languages`.
`test-reb-host-inputs` holds both. The patch needs no Chromium change and applies on top of `0045`.

V8 patch `0048` lets `reb-replay`
[follow a dispatcher](../../../docs/product/replay-tool-v1.md#following-a-dispatcher):
it reads everything the dispatcher reaches at every pause and writes what changed to
`states.bin`. It changes `src/reb-replay/` and its test file alone, so the V8 of a
browser stays the same. It applies on top of `0047`.

V8 patch `0049` makes a recorded call of the browser cost the same however many
elements a page has. The browser makes the elements of one interface by cloning one
object, V8 gave each clone the identity hash of its source, and the recorder looks
objects up by that hash, so all `div`s of a page shared one chain. Now a clone has no
hash until something asks for one, with or without a recording. A page cannot tell: the
hash is only a hint where to look in a table, V8 never says it, and objects that are not
cloned from a hashed one are as before. The patch also takes the allocations out of a
recorded call: short records are built in place, and room and lookups are used again.
No word of a stream changes. `test-reb-recording-cost` holds all of this and prints
`REB_RECORDING_COST`, the cost of a call among 100, 2,000 and 40,000 objects. The patch
needs no Chromium change and applies on top of `0048`. What a real page pays is in
[twin runs](../../../tools/twin_runs/README.md#measure-what-a-call-into-the-browser-costs).

V8 patch `0050` corrects the recorder where a real browser found it wrong. V8 asks the
browser whether an object may be accessed (`host_callback` kind 16) also in places
where nothing may be allocated on its heap: it looks for the name of an object's
constructor there, after the window of another site refused a page. The recorder gave a
new object its number with an allocation, and a build with V8's debug checks stopped
the page's process. While that question is open the recorder now allocates nothing on
the heap, and a number given there goes into its table with the next object that
crosses. `RebHostAccessCheckOfANewObjectAllocatesNothing` asks the question on that
path, and a debug check stands where any hook gives a number.
The patch also moves the place where the recorder looks for changes of memory the
browser keeps, such as the pixels of an `ImageData`: from where a call of the page's
begins to where it ends, before the page gets control back
([the contract](../../../protocol/native-recording-stream-v1.md#entities)). Before,
a change the browser made was recorded only after the page could have read it, and a
page that painted its own pixels between two calls left the recording in a replay.
`reb-replay` plays streams of both kinds. The patch needs no Chromium change and
applies on top of `0049`.

V8 patch `0051` closes three more gaps of that recorder, in complete and light
recordings. What an array, a `Map`, a `Set`, a regular expression, a boxed primitive
or a `Date` has besides its content is recorded, such as `index` and `input` on the
answer of `RegExp.exec` that a page posted to a worker. So are the prototype that
the browser chose for an object it made, and the `stack` of a `DOMException`, which
the browser captures before the page has the exception. `reb-replay` plays all three
and refuses a recording of an older browser that names such properties and does not
hold them. `test-reb-host-inputs` holds the rules, and `test-reb-replay-globals`
replays a page that reads such a `stack`. The patch needs no Chromium change.

V8 patch `0052` makes [the values](../../../docs/product/replay-tool-v1.md#values) that a
replay reads right, or marked. The variables a recipe names are read by the reader of
`0048`, which now also reads names at the top of a script, `this`, what an object is
beside its properties, and all globals of a WebAssembly module. Every copy of a script
is read, and a chain of comparisons is read before its first arm. A pause changes
nothing of the replay: `Debug::SetReadingDelegate` pauses without telling the rest of
V8 that a debugger is there, which would make `await` run another way. Outside of
`src/reb-replay/` that is all it changes: a browser never calls the function, and three
checks in `src/debug/debug.cc` and `src/wasm/wasm-debug.cc` ask whether it was called.
The program writes
`states.bin` for both kinds of site, and `tools/replay_values.py` makes `values.jsonl`
of it. The patch needs no Chromium change and applies on top of `0051`.

V8 patch `0053` lets `reb-replay` play what
[ordinary pages](../../../docs/product/replay-tool-v1.md#pages-of-real-sites) do and it
could not: an error nobody catches, options with getters, `isTrusted` of an event,
`new Image()`, records such as the headers of a `fetch`, a stream piped through
another, a second window, the documents that follow in a process after a navigation,
errors and dates the browser made before the page got them, lists the browser watches,
modules of JSON, and what the console reads of the page's objects. Where the recording
[leaves a choice](../../../docs/product/replay-tool-v1.md#where-the-recording-leaves-a-choice),
`replay.json` says what was chosen. A recording that ends in the middle of
page code is played to its end, and a match says what of the page's run the recording
does not hold.

The patch also changes the recorder in seven places, and the browser with it:

- A plain object that has a getter among its functions, such as `window.CSS`, is written
  whole. Before, the getter was marked as not kept, and no replay could go on.
- Memory that the page itself lets go of, as a WebAssembly memory does when it grows, is no
  longer marked as unreadable, unless the browser still holds it.
- A buffer of which the page hands over a part, as `socket.send(bytes.subarray(0, n))`
  does, is no longer marked as not watched when only the browser's own object for that buffer
  has the memory. When anything else in the browser gets it, the mark stands, also when that
  happens in a call that was not given the buffer.
- What a module of JSON, text or a style sheet exports is recorded, as the contract always
  said.
- A buffer that the browser gives a detach key before the page has it, as WebGPU does with
  the memory it maps, is written with its bytes. Before, it stood there as one the page had
  made, without them.
- An error that the browser made is written with the message V8 made it with, when that is not
  the one the page sees. V8 makes the first line of `stack` from it, and
  [no older recording says it](../../../docs/product/replay-tool-v1.md#the-first-line-of-a-stack).
- The `stack` of an error is made one piece before its first line is compared. Before, a build
  with V8's debug checks could crash there.

The message is one more cell of the error's record in
[the recording](../../../protocol/native-recording-stream-v1.md), and the other places do
not change the format. Older recordings play as before, but for one with a mapped buffer of
WebGPU, which leaves there, and one whose page read a stack with an unknown first line, which
is `matched_incomplete`.
`test-reb-replay-pages`, `test-reb-replay-page-objects`, `test-reb-replay-page-modules`,
`test-reb-replay-page-memory` and `test-reb-replay-page-refusals` record such pages complete
and light, and replay them. The last has calls that fail, and frames of other sites. Four
more places of V8 ask whether a replay runs, and do in a browser what they did before: the
result of an asynchronous WebAssembly call, which a replay gives in the order of the
recording, the timer and the wake-up task of `Atomics.waitAsync`, and the text of a stack as
it is made. The patch needs no Chromium change and applies on top of `0052`.

V8 patch `0054` lets a recording say where the page asked for more than the machine had,
because a page can tell and a replay cannot guess it:

- **A full stack.** The record says which functions stood where, counts those of
  WebAssembly too, and has a digest of the variables of the innermost one and the room below
  it. So a replay stops one of V8's own functions, such as `Math.max(...list)`, at the same
  call of many and as far in it. `src/execution/reb-page-variables.cc` reads the variables
  the same way in each compiler's code. A regular expression V8 had no stack to read, and a
  stack's text that the page's own formatter did not make because of a full stack, have the
  record too.
- **Memory the machine has not.** The page's requests for the memory of a buffer or a
  WebAssembly memory are counted, and the record of a refused one has its number. Before, a
  WebAssembly memory that could not be made was in no recording.

The [contract](../../../protocol/native-recording-stream-v1.md#where-the-stack-ran-out) has
the words. A page that never asks for more pays for the count of its requests and nothing
else. `reb-replay` refuses what the recording says was refused, gives everything else, and
says so when its own machine has no memory for it. A recording of an older browser plays as
far as before and is `matched_incomplete` where it does not say which call it was.
`test-reb-full-stack` records such pages complete and light, and replays them. The patch
needs no Chromium change and applies on top of `0053`.

V8 patch `0056` names the sources a build was made of. The build runs
`tools/reb-sources-digest.py` of the patch over V8's sources, the recorder writes the
digest in the
[first record of a stream](../../../protocol/native-recording-stream-v1.md#the-digest-of-the-sources),
and `reb-replay` compares it with its own: a replay that left or was refused then says when
the program was not built with the browser. Nothing is lost by a difference alone, and a
replay that matched says nothing of it. The patch needs no Chromium change and applies on
top of `0055`.

V8 patch `0039` moves the replaying code of those tests into a library,
`src/reb-replay/`, and adds the program `reb-replay`, which replays a recording
folder. In V8 it changes three places a browser runs, each behind one pointer that
only a replay sets: the name of a callback, a stack check and the depth of a stack
overflow. The targets are `v8:reb_replay` and `v8:reb-replay`, only in a build that
is no component build. `tools/check-native-replays.py` runs the program in the
V8 jobs on every JavaScript recording the cctests left, reads both streams again by
itself, and then breaks recordings on purpose. See
[the replay tool](../../../docs/product/replay-tool-v1.md).

V8 patch `0030` makes Liftoff append every Wasm control-flow decision and the
Wasm records of that contract (modules, instances, entries, callees, traps,
landings, unwinds, stops, memory growth and JSPI switches). `--reb-recording`
then implies `--liftoff-only` and turns off the native module cache, inlining of
Wasm into JavaScript, deopts, growable stacks and deserialized code, so no Wasm
function runs in a tier that records nothing. A function that Liftoff cannot
compile, or a build that is not x64 or arm64, stops the process instead of
running unrecorded. The inline append (x64 and arm64) uses the scratch
registers and calls the recorder out of line only for a full word. The
arm64 half is compiled and its cctests run in V8's arm64 simulator in the
`standalone-runtime-arm64` job; no arm64 hardware has run it. The
`test-reb-wasm-flow` cctests run in the native V8 CI jobs; their vectors come from the independent model in
[`tools/wasm-flow`](../../../tools/wasm-flow/README.md), and `make
wasm-flow-check` fails when the copy inside the patch drifts from the model.

With `0029` and `0030` both present the stream holds the records of both, and
the decoder of the `test-reb-js-recording` cctests follows both: it reads the
module bytes of each `wasm_module` blob, keeps Wasm frames on the same stack as
the JavaScript frames, and takes the decisions and return bits of each from the
stream. `RebJsCrossesIntoWasmAndBack` runs one program that calls Wasm from
JavaScript and JavaScript from Wasm, four levels deep and with exceptions across
both, and the decoder must end with every word used and the `mark()` calls and
stacks of the real run. `RebJsWasmCallsJavaScriptThatCallsWasm` and
`RebJsWasmCallsJavaScriptThatCallsWasmThatTraps` run the nesting that decoder
cannot take apart, because it has no Wasm bytecode: JavaScript calls Wasm A, A
decides and calls a JavaScript import, that JavaScript decides and calls Wasm B,
B decides and returns (or traps, and the JavaScript catches it), and A decides
again. They check the marks and the shape of the stream and leave the recording;
the reader's job judges the decisions. `RebJsUncoveredClearsOnlyTheJavaScriptBit` shows that a
recording isolate claims both coverage bits and that a `js_uncovered` takes back
the JavaScript bit alone. The JavaScript runs of that file set the Wasm flags
that `--reb-recording` implies, as they do for the JavaScript tiers.

The Wasm cctests read their streams through that decoder too, because
JavaScript runs in the same sessions and its decisions are in the same branch
words. A decision with no JavaScript frame on the stack is Wasm's. Where a
JavaScript frame called Wasm, its own return bit follows the last Wasm decision
with no record between, and only the bytecode of both languages says where the
Wasm ends; the cctest decoder does not run Wasm, so there it takes the model's
number of Wasm decisions after each Wasm record, and the comparison with the
model is made on what is left. For every scenario that a JavaScript function
calls, and for the standalone JSPI and optimized-caller tests, the run
also checks that the number is not a free parameter: a reader with no numbers
refuses the stream, any number off by one in either direction is refused, and so
is a stream with one JavaScript return removed or added. `site_loop_end_js` is the
scenario in which the last Wasm decision and the return that follows are both 0.
Every scenario, and every test that takes numbers from the model, is also written
by `REB_WASM_FLOW_DUMP_DIR` (`<name>.words` and `<name>.module<i>.wasm`), so that
a reader that has both bytecodes can read the same streams without the numbers.
`tools/wasm-flow/decoder.py` cannot follow JavaScript frames, so it does not read
these dumps; a reader that follows both languages does.

With `REB_COMPLETE_RECORDING=1` the launcher starts the recorder, adds
`--js-flags=--reb-recording` (`REB_LIGHT_RECORDING=1`: `--reb-recording-inputs`; refused before any window opens by a Brave whose
V8 lacks the flag) and passes `--reb-complete-recording`,
`--reb-recorder-socket=<path>` and the session's `--reb-broker-token-file`.
Chromium patch `0072-record-recording-streams-per-isolate` is the whole change
to upstream files: three calls in Blink that tell
`renderer/native_recording_sink.cc` an isolate exists
(`V8Initializer::InitializeV8Common`), what kind of worker it belongs to
(`WorkerThread::InitializeOnWorkerThread`) and that it is going away
(`WorkerBackingThread::ShutdownOnBackingThread`), through the Blink-only
`renderer/native_recording_blink.h`. No Brave patch is needed: the relay is
started by `NativeProbeSession::StartSession` and the V8 flag comes from the
launcher.

- `browser/native_recording_relay.cc` holds the browser's connection to the
  recorder (the same token as the broker, over `ConnectNativeLocalIpc`) and asks
  it for rings. It runs on the UI thread with every wait bounded: 5 seconds for
  an answer, then no new attempt for 10 seconds; a release waits for nothing. The
  connection is made non-blocking, because macOS ignores `MSG_DONTWAIT` on a send
  to a full stream socket and would hold the thread until the recorder reads.
  It counts the renderers it could not announce and the requests the recorder did
  not answer in full, and writes the counts to `<recorder socket>.browser-status`
  from a task that may block, which `reb-recording-verify --browser-status` reads.
  A browser without the relay never starts a complete recording. The launcher decides whether a Brave has
  the recorder by searching its browser code for the switch name
  `reb-recorder-socket`, which only this file defines.
- `browser/native_probe_host.cc` sends each renderer one large ring for its main
  thread and fifteen small ones in `NativeProbeClient.GrantRecordingRings`, right
  after the renderer's configuration and before any page script can run, and
  answers `NativeProbeHost.RequestRecordingRings`. A renderer that gets fewer
  rings than asked, or that the recorder did not list, leaves one
  `recording_rings_unavailable` gap event, and the recorder records the missing
  rings in its manifest. It announces each renderer to the recorder first, spaces
  a renderer's later requests 50 ms apart (joined, never dropped), and says once
  with `recording_ring_limit_reached` that a renderer holds the 256 it may.
  `native_probe_session.cc` announces a renderer that has no probe channel and
  says so with `recording_process_without_probe`.
- `renderer/native_recording_sink.cc` maps the rings, lets each thread claim one
  with a compare-and-swap in the file, installs V8's sink over it and copies
  every native event the thread emits into its stream. A thread waits for the
  recorder only while `NativeProbeSink::IsCompleteRecording()` holds and gives
  up visibly otherwise. A second isolate on a thread that already has a stream
  (one stream is one isolate) gets no stream: it is counted in `unserved_threads`
  and the recording reads not complete.

**Which processes record.** The V8 flag `--reb-recording` reaches V8 only through
`--js-flags`, and at the pinned Chromium (157.0.8103.79) only renderers receive
or read that switch: `RenderProcessHostImpl` copies it to a renderer
(`render_process_host_impl.cc`), `blink::Initialize` hands its value to
`gin::IsolateHolder::Initialize` (`blink_initializer.cc`), and the GPU and
utility process hosts do not copy it. The proxy resolver's isolate in a utility
process initialises V8 with no flags (`proxy_resolver_v8.cc`), the browser
process never initialises V8 from it, and a snapshot builder is not started with
the browser's command line. So the isolates the flag reaches are Blink's: the
main isolate (`V8Initializer::InitializeMainThread`) and every worker, worklet
and service worker isolate (`V8Initializer::InitializeWorker`), both through
`InitializeV8Common`, which patch `0072` hooks. Not covered: processes other than
renderers, and renderers whose threads have no ring because the session does not
record them (the browser's own WebUI pages, which the session reports as
excluded, and renderers of a browser context the session does not own, which it
does not report). They carry the flag, run only the interpreter, and hold what
V8 records for an isolate with no sink in memory up to its bound (64 MiB for each
isolate) before it is counted as dropped. Excluding them takes a per-renderer
`--js-flags`, which only a Brave build can prove, so it is left to the first
build. Isolates that Blink creates through no path of `InitializeV8Common` (none
is known in the renderer; this was read from Chromium's sources, not from a
build) would have a stream and no sink without being counted; a build with the
flag on is where that is checked.

`./tools/check-native-probe-admission.sh` compiles the real sink, the real
relay and the real transport hooks against Chromium stand-ins and runs them
against V8's own stream writer (extracted from V8 patch `0028`), the real
recorder as a process and the real verifier: two streams of one renderer reach
the disk whole, with every event, and the cases in
`tools/native-probe-admission/README.md` cover the refusals, the waiting rule
and the unserved threads. After a Brave build, the exact commands and the
verdict that proves the rest are in
[the live check](../../../docs/development/complete-recording-live-check.md).
What only a Brave build proves:

- that the renderer sandbox lets a thread map a ring descriptor that arrived as
  a `mojo_base.mojom.File` (the shared queue travels as a shared memory region,
  not a file), including the fileport route macOS takes for a descriptor sent
  between processes;
- that `__ulock_wait` and `__ulock_wake` (macOS) and `futex` (Linux) are usable
  from the renderer as the ring header uses them, and that the Linux code path
  compiles;
- the GN dependencies of the new files, the Mojo-generated `file` handle in
  `native_probe_transport.mojom`, and every `-Wunsafe-buffer-usage` error of
  Chromium's own build in files the host check cannot include;
- that the three Blink hooks run at the points the pinned sources have them: the
  main isolate exists before the first ring arrives and attaches when it does, a
  worker's kind is known after its isolate, a worker's isolate is destroyed on
  its own thread, and service workers and worklets have their global scope there
  at all;
- rates: how many words per second a real page produces and how long its
  threads wait; the measured throughput of the recorder is in
  [its README](../../../services/recorder/README.md);
- the x86-64 and Linux builds of the Chromium files: the host check compiled
  them for arm64 macOS only. CI compiles the ring header's futex path and the
  recorder on Linux, not the Chromium files.

## Native JavaScript invocation identity (opt-in)

Rebuilt browsers can give each call of every armed function (for example
the hCaptcha challenge frame's `window.hsw`) an invocation identity that V8
carries across the call's awaits and promise jobs. Write the site file with
`tools/native-js-invocation-site.py` and launch with
`REB_NATIVE_JS_INVOCATION_SITES=/absolute/path/sites.json`; the launcher adds
`--js-flags=--reb-js-invocation-capture` (which implies the dispatch flag's
compile-path settings) and `--reb-js-invocation-sites=<path>`, and the session
requires the VM category. `REB_NATIVE_JS_INVOCATION_DIGESTS=1` adds
`--reb-js-invocation-digests`, the sensitive opt-in for settled-value digests.
V8 patch `0011` assigns and propagates the identity through the
continuation-preserved embedder data slot without changing what Blink's task
attribution reads; Chromium patch `0021` installs the callbacks for the
main-thread isolate only and records `js_invocation_request` beside
`request_initiated`. Wasm `br_table`, `call_indirect` and guest invocation
records carry the current context. V8 patch `0023` and Chromium patch `0066`
record every call: V8 carries and settles only the starts the renderer
recorded, and each start takes its site's ordinal. With
`REB_NATIVE_JS_INVOCATION_LIVE=1` the launcher also passes
`--reb-js-invocation-sites-generation=<path>`: the broker writer polls that
generation, rereads the site file as a version 2 slot table, and the browser
sends it to every renderer with `UpdateJsInvocationSites`, so the running
capture follows the saved set. A slot keeps its site for the browser's
lifetime; a table that renumbers one is refused with a gap. V8 patch `0025`
and Chromium patch `0067` add the revision callback, which copies the sites
again without ending calls in flight. Workers are unsupported.
See the
[wire contract](../../../protocol/native-js-invocation-v1.md) and the
[design](../../../docs/product/native-js-invocation-v1.md).
`./tools/check-native-probe-admission.sh` covers the renderer ordinals, digest
gating and request states; the `RebNativeJsInvocation*` cctests run in the
native V8 runtime workflow.
