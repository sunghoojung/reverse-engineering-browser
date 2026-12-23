# Native JavaScript dispatch observations v1

This path instruments Brave/V8 bytecode generation directly. There is no CDP,
page JavaScript, debugger, or caller-fed sampler. The design review, including
why each limit below exists, is
[native JavaScript dispatch-site probe v1](../docs/product/native-js-dispatch-v1.md).

## Enablement

Rebuild Brave with the tracked V8 patches `0010` and `0034`, Chromium patches
`0020` and `0073` and the overlay. Launch a native live session with
`REB_NATIVE_JS_DISPATCH_SITES=/absolute/path/sites.json`. The launcher adds
`--js-flags=--reb-js-dispatch-capture` and
`--reb-js-dispatch-sites=` with its own copy of the file. The category mask must
include VM (512). The site file is read once per session, must be identical
for the browser lifetime, and changing it needs a browser restart. The flag
alone arms nothing, and the file alone emits nothing.

While the V8 flag is set, the lazy compile dispatcher and parallel compile
tasks are off, so all JavaScript bytecode is generated on the thread of its
isolate: the main thread for a document, its own for a worker. Only
a script whose text an armed site names (same UTF-16 length and SHA-256) takes
the capture compile path: it bypasses the in-memory compilation cache, a code
cache for it is rejected and none is produced, a streamed compile of it is
redone on that thread, and its source positions are recorded eagerly. Every
other script keeps code caching, streaming, the compilation cache and lazy
source positions. Functions that contain an armed site are never optimized, so
an armed script is not performance-neutral.

## Workers

With Chromium patch `0073` the same site file arms every isolate of a renderer.
An older browser, v0.6.0 included, installs the V8 callbacks for the main
thread only: its workers leave no record and no gap. The launcher looks in the
browser for the realms it knows, prints `js_dispatch_workers=on`,
`browser_unsupported` or `unknown` in its switch line, and has the session
summary report `js_dispatch_workers_unsupported` or `js_dispatch_workers_unknown`.
Only a worklet that runs on the main thread, such as a paint worklet, is refused
by an older browser as input.

**No worker kind has been observed yet.** No browser has been built with patch
`0073`, so the table says what the code is written to do, not what was seen. V8
cctests cover isolates on their own threads, and host tests cover the renderer
sink and the Blink header; the patch itself has never been compiled. The first
real run that settles each row is in the
[paired release checks](../docs/development/paired-release.md).

| Realm | Written to record | `frame_id` of the record | Owner (offset 80) |
| --- | --- | --- | --- |
| Document | yes | its frame | 0 |
| Dedicated worker, nested ones, blob, data and module ones | yes | the worker's own context | the document or worker that created it |
| Shared worker | yes | the worker's own context | 0: several documents can share it |
| Service worker | yes | the worker's own context | 0: it outlives its pages |
| Worklet, audio worklet | yes | the worklet's own context | its document; 0 for a shared storage worklet |
| ShadowRealm, or a context already destroyed | no | none | an input gap |

A worker's own context is the 64-bit fold of its execution context token. The
worker's [`script_compiled`](native-compiled-scripts-v3.md) records carry the
same number as their execution context, and its network rows as their
`frame_id`. A script loaded with `importScripts` runs in its worker's context
and is a script of its own, with its own text and sites.

- Every worker has its own isolate, so script IDs and activation IDs restart
  in it. Scope both by session, process, thread and `frame_id`. The system can
  give an ended worker's thread ID to a later one.
- Site ordinals and the gaps below are counted by each thread for itself, so a
  missing ordinal says which thread lost the record, but only when that thread
  recorded the same site again afterwards. What a thread lost after its last
  record of a site, such as a worker that ends while the ring is full, leaves no
  missing ordinal: it is only in the ring's drop counter, which counts for the
  whole renderer process and names no thread. So the missing ordinals can add up
  to less than the counter, and a worker whose records end is not thereby known
  to have stopped dispatching.
- A site that a document or a worker compiled before the configuration arrived
  is reported when the configuration arrives, whether the isolate is idle, runs
  or is inside an endless loop (V8 patch
  `0047-report-sites-when-a-configuration-arrives`). It stays unobserved until
  its function compiles again. A browser without that patch reports it only at
  the isolate's next compile, so one that compiles nothing more never does; the
  session then has no record and no gap for it, and names what it can as a
  [quiet site](#quiet-sites).
- `tab_id` is usually 0, because the browser finds a tab through a frame. A
  dedicated worker's tab is that of the document its owner chain ends in.
- Complete recording and JavaScript invocation sites do not follow this table;
  each has its own contract.

## Site file

`native-js-dispatch-sites-v1` is exact compact canonical JSON (keys sorted,
no whitespace, no trailing newline), at most 128 KiB, validated by
[the schema](native-js-dispatch-sites-v1.schema.json). The browser refuses the
whole capture over any other spelling and reports nothing, so the launcher
checks the named file before anything starts, refuses a broken one with its
cause, and passes the browser a copy in this spelling from the session folder:

```json
{"sites":[{"anchor_offset":120,"artifact_id":"12","artifact_sha256":"<64 lowercase hex>","byte_offset":118,"shape":"switch","source_length":456,"source_sha256":"<64 lowercase hex>"}],"version":1}
```

- 1 to 256 sites, each `(source_sha256, anchor_offset)` unique. The bound is
  the record's one-byte site slot.
- `shape` is `switch`, `indexed-call`, `indexed-read` or `compare-chain`. The
  last two need a browser built with V8 patch `0034`; an earlier one refuses a
  whole file that names them. The launcher looks in the browser for the shapes
  it knows, passes an earlier one only the first two, and prints how many sites
  it left out. When none is left it refuses the launch.
- `source_sha256` is SHA-256 over the script text as UTF-16LE code units.
  The text is the artifact decoded as strict UTF-8 with one leading U+FEFF
  removed; a lone surrogate, which compiled script text keeps as its own
  three-byte sequence ([compiled scripts](native-compiled-scripts-v3.md)), is
  its own code unit, not the U+FFFD a reader shows for it. `source_length` is
  its length in UTF-16 code units and `anchor_offset < source_length` is the
  UTF-16 offset of the anchor, which depends on the shape:

  | Shape | Source | Anchor |
  | --- | --- | --- |
  | `switch` | `switch (k)` | the `switch` keyword |
  | `indexed-call` | `t[k](...)`, `t[k].call(...)`, `t[k].apply(...)` | the `[` |
  | `indexed-read` | `t[k]` read as a value, as in `const h = t[k]` | the `[` |
  | `compare-chain` | the first `k === 1` of an if ladder on `k` | the first character of `k` |
- `artifact_id`, `artifact_sha256` (raw artifact bytes) and `byte_offset`
  (the static site's UTF-8 `location.byte_offset`) record where the site came
  from. The browser validates their format and does not use them for matching.

The analyzer writes this file from static interpreter-candidate sites. An
aliased call (`const h = t[k]; h(s)`) is one entry, at its read. A self call
(`h = h(s)`) is one entry for every read that can supply the next handler, all
with the self call's `byte_offset`, or none. See the review for the forms that
are refused and why.

The browser sends the renderer only fixed 44-byte site records
(little-endian): `source_sha256` (32 bytes), `source_length` (u32),
`anchor_offset` (u32), `shape` (u8, 1 switch, 2 indexed call, 3 indexed read,
4 compare chain) and 3 zero bytes. The renderer never parses JSON.

## V8 embedder interface

`include/v8-callbacks.h` and `include/v8-isolate.h` gain
`v8::JsDispatchSite`, `v8::JsDispatchObservation`, `v8::JsDispatchCallbacks`,
`Isolate::SetJsDispatchCallbacks` and `v8::JsSitesChanged`. V8 pulls the
embedder epoch (0 means inactive) at bytecode generation and before each trace,
and pulls the armed sites when the epoch changes. An isolate that reaches
neither never looks, so the embedder calls `JsSitesChanged` once its new sites
can be read: every isolate with the callbacks then pulls the epoch on its own
thread, from an interrupt if it is running and from a task if it is idle. Any
thread may call it and it waits for none of them. The renderer calls it when a
configuration with dispatch or invocation sites is in the sink, and at each
revision of the invocation sites. `enabled(epoch, slot)` runs before any frame
walk or handle and must not allocate or call into V8. `observe` and `status`
run synchronously on the isolate thread and must not execute JavaScript,
allocate V8 objects, block or perform I/O. `kJsDispatchSiteLimit` is 256
(8 before V8 patch `0023-track-every-call-of-up-to-256-sites`). V8 keeps its
armed sites and per-function anchors in tables sized when a configuration or
an armed function's bytecode is made, never on a dispatch. Armed functions
are kept by script and function for as long as their script lives, so a
parent walk finds every armed frame however many functions are armed. The
parents of the 256 most recent activations are kept; an older activation
reports `parent unknown` on its later dispatches, and its first dispatch,
which a consumer links from, always carries the parent. Activation IDs are
never reused in an isolate: after 2^30 - 1 of them V8 stops reporting new
activations and reports the `ids_exhausted` site status once per
configuration and slot.

## Renderer admission and loss

Blink admits an observation from a live local document, with its frame
identity, or from a live worker or worklet, with its own and its owner's
context identity; a slot past the one-byte field is refused as
input, never narrowed. The renderer sink rechecks the configuration
generation, session, VM category and expiry, then records every dispatch with
the site's next ordinal on that thread. There is no per-configuration or per-site count:
each record is fixed-size work on the thread that dispatched, and records travel through
the existing 8,192-slot renderer ring and browser bridge, which count what
they cannot hold.

Each gap below is written once per thread and configuration. The per-thread
counts take about 1.1 KiB, allocated at a thread's first armed dispatch or gap.
A gap that a full ring refuses is held with its own thread, frame and time, and
follows the next record of the process that the ring takes, or is written
[before the ring closes](native-stream-end-v1.md#the-last-counts). Its thread may
have ended by then.

| Loss | Visible as |
| --- | --- |
| Emitter rejected a record | one `gap`, `native_js_dispatch_transport_unavailable` |
| Record invalid, or its context has no identity above | one `gap`, `native_js_dispatch_input_unavailable` |
| Armed after its function was compiled | one `gap`, `native_js_dispatch_site_<n>_compiled_before_arming` (`n` is the slot, 0 to 255), per slot, when the configuration arrives |
| V8 used every activation ID of the isolate | one `gap`, `native_js_dispatch_ids_exhausted` |
| Renderer ring full | the ring's existing drop counter, and a missing site ordinal if the thread records that site again (see [Workers](#workers)) |

Gaps are `vm` category events whose payload is the reason text. Renderers from
earlier builds also wrote `native_js_dispatch_budget_incomplete` (256 per
configuration) and `native_js_dispatch_site_budget_incomplete` (64 per site);
readers still name them.

## Quiet sites

A session can look armed and say nothing about a script that holds an armed
site. The backend therefore names each execution context that has a
`script_compiled` record of an armed site's text and neither a record nor a
`compiled_before_arming` gap for that site. It says only that: compiled here,
no record and no gap. The site may not have run, and in a live session its
record may not have arrived yet. It is not a known loss and does not change the
completeness verdict.

- The armed sites are the launcher's copy of the site file beside the event
  store, so a stored session opened later is checked too.
- A context is a frame or a worker. The documents a frame shows in one process
  share it, so a record from any of them counts for it. A gap names a thread
  and no context, so it counts for every context of that thread.
- Quiet contexts are ordinary for a paint worklet: Blink loads its script into
  several scopes and paints in one.
- The compile record has the digest of the UTF-8 text V8 saw and the site file
  that of its UTF-16 units, so the two are joined through the site's
  `artifact_sha256`. Where that artifact starts with a byte order mark, the
  digest without it is computed from the stored bytes.
- **A script compiled before the configuration reached its process has no
  compile record either**, because the sites and the compile records start with
  the same configuration. Its `compiled_before_arming` gap is then all the
  session has of it, and names the thread. Two cases have no gap: a function
  that was not compiled yet, which is armed when it compiles, and a browser
  without V8 patch `0047`. A site whose text the session stores, with no compile
  of it recorded and no gap, is reported as `stored_without_compile`. When
  another context's compile of the same text was recorded, only a gap shows the
  earlier one.

The session summary has the contexts in `js_dispatch_sites`, with the checks
`js_dispatch_sites_quiet` and `js_dispatch_sites_compile_not_recorded`
([HTTP API](http-api.md#session-summary)). The opcode workspace of an armed
script names its contexts in a `native-js-dispatch-quiet` omission. A summary
looks up only the armed texts and the contexts and threads that compiled them,
so its cost does not grow with the session's other scripts.

## Wire contract

Event type `js_dispatch_observation` (numeric 21), category `vm`, envelope
protocol 3. `session_id`, `sequence_number`, `monotonic_time_ns`, `process_id`,
`thread_id` and `frame_id` are nonzero. In a worker or worklet `frame_id` is its
own context, as [above](#workers). `artifact_id`, `parent_event_id`,
`navigation_id`, `request_id` and `flags` are zero; `tab_id` may be set by the
browser bridge. Wide identities are decimal strings in JSON.

The payload is exactly 128 bytes, little-endian, version 4:

| Offset | Field | Type | Rule |
| --- | --- | --- | --- |
| 0 | version (4) | u16 | 1 to 3 are still read, as below |
| 2 | size (128) | u16 | |
| 4 | shape | u8 | 1 switch, 2 indexed call, 3 indexed read, 4 compare chain |
| 5 | selector kind | u8 | 1 integer, 2 non-integer number, 3 string, 4 symbol, 5 undefined, 6 null, 7 boolean, 8 BigInt, 9 object |
| 6 | site slot | u8 | 0 to 255, index in the site file |
| 7 | flags | u8 | bit 0 new activation, bit 1 parent unknown, bit 2 parent search truncated, bit 3 handler span present; other bits zero |
| 8 | script ID | u32 | nonzero V8 script ID, scoped to the renderer process isolate |
| 12 | anchor offset | u32 | UTF-16, below source length |
| 16 | source length | u32 | UTF-16, nonzero |
| 20 | selector low 32 bits | u32 | integer: low 32 bits of the two's-complement value; boolean: 0 or 1; otherwise 0 |
| 24 | handler script ID | u32 | nonzero only with flag bit 3 |
| 28 | handler start | u32 | UTF-16 source position, with flag bit 3 |
| 32 | handler end | u32 | above handler start, with flag bit 3 |
| 36 | activation ID | u32 | nonzero |
| 40 | parent activation ID | u32 | 0 when none; nonzero only below the activation ID and without flag bits 1 and 2 |
| 44 | site ordinal | u32 | this dispatch's ordinal among the site's dispatches on its thread in its configuration, from 0 |
| 48 | source SHA-256 | 32 bytes | the armed site's key |
| 80 | owner context | u64 | the `frame_id` of the document or worker that created this one; nonzero for a dedicated worker, 0 for a document, shared or service worker, either for a worklet |
| 88 | realm | u8 | 1 document, 2 dedicated worker, 3 shared worker, 4 service worker, 5 worklet, 6 audio worklet |
| 89 | reserved, all zero | 39 bytes | |

Version 3, which no release wrote, has zeros from offset 80 and counts ordinals
for the whole renderer; it and earlier versions were written for documents
only. Version 2, written up to release v0.6.0, is version 3 with only shapes 1 and
2. Version 1, written by earlier builds, is read with its own rules: site slot 0
to 7, a u16 site sample index below 64 at 44 and a u16 configuration sample
index below 256 at 46.

A `switch` or `compare chain` record has no handler span. An `indexed call`
record has one only when the callee is a JavaScript function with a script, and
an `indexed read` record only when the value read is one.

An `indexed read` record says which handler the program picked, not that it
called it. V8 cannot know what happens to a value it read; that the read feeds
a call is the analyzer's static claim. A read that throws is not recorded. A
`compare chain` record holds the value the first test compared, which is the
value the whole ladder selects on, and does not say which arm ran. Selector
contents beyond these bits, arguments, receivers and string contents are never
copied. Unknown versions, sizes, enum values, flag bits, nonzero reserved bytes
and inconsistent fields are rejected consistently by C++, Rust and
JavaScript.

## Identity

The record names a site by `(source_sha256, source_length, anchor_offset,
shape)`, the same key as the site file. The analyzer joins it to a captured
JavaScript artifact whose decoded text has that key, and to the static site
whose JavaScript anchor maps to that UTF-16 offset. Activation IDs are scoped
to one isolate; a parent is the nearest enclosing armed
frame at the child's first admitted dispatch and only when that frame has
already dispatched in the same configuration.

## Analyzer join and arming export

The opcode workspace (producer 2.17.0) retains a record as a
`native_js_observations` row only for a JavaScript artifact of the same
session, and for a document's record the same frame, whose decoded text has the
record's key. A worker's record joins every artifact of the session with that
text: that artifact can carry the page's frame (its response), the worker's
context (a script a request stack named) or frame 0 (a compiled source), and a
text already stored leaves no second compiled source. The row's `realm` and
`context_id` say where it ran. It then joins the row to the
classified site whose `location.anchor_offset` (VM detector producer 1.10.0)
maps to the record's UTF-16 anchor and has the same shape. A malformed record
is counted as the workspace omission `native-js-observation-invalid` where its
key names the artifact's text: a document's in the artifact's frame, a
worker's or worklet's in any frame. A record that no
analyzed artifact matches is counted as the analysis input-coverage omission
`native-js-observation-unmatched`; it is never attached by URL or by guessing.
A self call has several anchors, listed as `location.read_anchor_offsets` (VM
detector producer 1.16.0); a record at any of them is that self call's. In a
self call the loop function reads the first handler and each handler reads the
next one before it returns, so every step after the first is an activation of
its own whose parent is the loop's. Another armed interpreter that such a
handler runs before its own read has `parent unknown`, because the handler's
activation has not dispatched yet.
Claims, nesting and the omissions are specified in
[observed claims and nested guests](vm-opcode-workspace-v2.md#observed-claims-and-nested-guests).

The workspace's `js_dispatch_arming.file` is the site file for its armable
interpreter candidates, with every refused candidate and its reason listed
beside it; see the
[arming export](vm-opcode-workspace-v2.md#native-javascript-arming-export).
Save that text as the file named by `REB_NATIVE_JS_DISPATCH_SITES`. Exporting
or saving it arms nothing until a new browser launch reads it.

## Validation boundary

`include/reb/js_dispatch.hpp` is the core encoder, decoder and validator; the
overlay's `common/native_js_dispatch.h` is the renderer copy. The broker,
`tools/validate-evidence-store.py` and the evidence package accept the event
only through these rules; an exported package keeps its metadata, never the
selector bits, handler span or source key. `make native-tests` runs
`tests/js_dispatch_test.cpp`, which sets every field through both copies and
requires identical bytes, then checks every validation rule.

`build/reb-native-js-dispatch-golden --case <mode>` emits one event through the
overlay encoder and the core JSON writer. Its valid cases name the owned fixture
[`tools/fixtures/native-js-dispatch/two-level-vm.js`](../tools/fixtures/native-js-dispatch/README.md),
an outer `switch` interpreter whose handler runs an inner `ops[code[pc++]](s)`
interpreter, with the fixture's real key and anchors. These are authored
records: they prove that the producers and readers agree, not that a rebuilt
Brave emitted them. Live acceptance needs the pinned replay, the V8 cctests and
a rebuilt Brave run on that fixture.
