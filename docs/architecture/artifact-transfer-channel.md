# Artifact Transfer Channel - Low-Level Design

## Purpose

JavaScript files, WebAssembly modules, source maps, and explicitly approved
response and request bodies can be much larger than a probe event. They use a dedicated
browser-process transfer channel and never enter the renderer event ring, event
broker queue, or inline event payload.

The implemented development paths are:

```text
browser-process response-body tee ----------------------+
renderer dynamic-code/WASM callback                     |
  -> one-way bounded Mojo submission                    |
  -> browser-process capture boundary ------------------+
  -> bounded artifact queue
  -> authenticated artifact socket
  -> reb-artifact-receiver
  -> durable acknowledgment
  -> immutable content-addressed blob
  -> versioned manifest record
  -> research UI artifact API
  -> Sources workspace
```

The tracked Brave integration captures JavaScript and WebAssembly responses,
accepted dynamic JavaScript source, and byte-buffer WebAssembly compilation,
module construction, and instantiation. `reb-artifact-producer` exercises the
same socket and acknowledgment contract in deterministic end-to-end fixtures.

## Ownership boundaries

- Renderer probes emit bounded `NativeProbeEvent` records through the fast
  event transport. Authorized generated-source hooks may also submit one
  bounded immutable artifact to the browser over one-way Mojo.
- Renderer probes must not open the artifact channel, write files, hash large
  buffers, or wait for artifact storage.
- The browser process owns artifact authorization, identifiers, metadata, and
  transfer scheduling.
- The artifact receiver owns byte limits, streaming validation, hashing,
  immutable storage, and manifest publication.
- The event broker continues to own normalized low-latency evidence events. It
  is not in the artifact byte path.
- The UI reads artifact metadata and bounded content windows. It never executes
  captured bytes.

An event and an artifact join through `session_id`, `navigation_id`, `frame_id`,
`artifact_id`, and `creator_event_id`. Runtime-generated artifacts additionally
carry `execution_context_id` and `capture_origin`. Unknown parent artifacts and
creator events remain zero rather than being inferred. Capture and
interpretation remain separate.

## Wire frame

Each stream item is a fixed header followed by three byte ranges:

```text
+---------------------------+ offset 0
| ArtifactHeader (128 B)    |
+---------------------------+ offset 128
| source URL (url_size)     |
+---------------------------+
| MIME type (mime_type_size)|
+---------------------------+
| original content bytes    | content_size
+---------------------------+
```

The fixed header is standard-layout and trivially copyable. Both
`include/reb/artifact.hpp` and Brave's tracked
`common/native_artifact_header.h` assert every field offset and the 128-byte
size. Native tests assert that the two definitions remain ABI-identical.

| Offset | Size | Field | Rule |
| ---: | ---: | --- | --- |
| 0 | 4 | `magic` | `0x41424552` |
| 4 | 2 | `protocol_version` | `1` |
| 6 | 2 | `header_size` | `128` |
| 8 | 2 | `kind` | JavaScript, WASM, source map, response body, Canvas data URL, bytecode buffer, guest adapter, request body, request target, request headers, response headers, cookie list, stack, Wasm error ([numbering](../../protocol/native-network-v3.md)), WebSocket messages ([15](../../protocol/native-websocket-v1.md)) |
| 10 | 2 | `flags` | bit 0 marks sensitive content |
| 12 | 4 | `reserved0` | zero |
| 16 | 48 | correlation IDs | six unsigned 64-bit values |
| 64 | 8 | `content_size` | checked before content is read |
| 72 | 4 | `url_size` | 1 byte to 2 MiB, url::kMaxURLChars |
| 76 | 4 | `mime_type_size` | 1 to 255 bytes |
| 80 | 32 | expected SHA-256 | all zero if the sender omits preverification |
| 112 | 8 | `execution_context_id` | stable renderer context ID, or zero when unavailable |
| 120 | 2 | `capture_origin` | unknown, network response, dynamic JavaScript, WASM compile/module/instantiate, Canvas, runtime typed array or allocating script, native Wasm guest, network request, request stack, stack script ([numbering](../../protocol/native-network-v3.md)) |
| 122 | 2 | `reserved1` | zero |
| 124 | 4 | `reserved2` | zero |

The stream uses exact native frames only between matching local builds. A
socket transport must authenticate the browser bridge before it accepts the
first frame. Unsupported versions, flags, enum values, nonzero reserved bytes,
invalid printable UTF-8 metadata, truncated ranges, and digest mismatches fail
closed.

The receiver replies with a fixed 32-byte acknowledgment containing the
artifact identifier and receive status. Accepted means the immutable blob
and manifest entry were committed. Brave emits success only after matching that
acknowledgment to the queued artifact.

## Streamed artifacts (version 2)

Network bodies are streamed so the browser never holds a whole body: script and
Wasm responses, response bodies and request bodies. So are the message logs of
WebSockets. Version 1 whole frames stay
valid on the same connection for everything else.

A stream starts with the 128-byte header above with `protocol_version` 2,
followed by the URL and MIME type. Its `content_size` and expected digest are
zero. A `request_body` stream may leave `creator_event_id` zero; its end frame
then names the creator, because that record is emitted when the read ends.
Every later frame is this fixed 80-byte header, followed by `data_size` bytes
for a data frame:

| Offset | Size | Field | Rule |
| ---: | ---: | --- | --- |
| 0 | 4 | `magic` | `0x53424552` |
| 4 | 2 | `protocol_version` | `2` |
| 6 | 2 | `frame_size` | `80` |
| 8 | 2 | `op` | 1 data, 2 checkpoint, 3 end, 4 abort |
| 10 | 2 | `completion` | end of a script or module of a network response: 1 aborted, 2 cancelled, 3 unobserved; else zero |
| 12 | 4 | `data_size` | 1 to 65,536 for data, else zero |
| 16 | 8 | `session_id` | the authenticated session |
| 24 | 8 | `artifact_id` | the open stream |
| 32 | 8 | `value` | checkpoint: the snapshot's artifact ID; end: the deferred creator, else zero |
| 40 | 8 | `content_size` | checkpoint and end: every byte sent so far |
| 48 | 32 | expected SHA-256 | checkpoint and end: digest of those bytes, or zero |

Streams of different artifacts interleave. The receiver appends data to the
stream's temporary file and hashes it as it arrives. A checkpoint copies the
bytes so far into a new blob and publishes it under the snapshot ID while the
stream stays open; this is how a body that is still arriving (server-sent
events, long polling) is retained as partial. An end checks the size and digest
and publishes the stream like a whole frame. An abort discards it. The manifest
record format does not change.

Every frame is acknowledged with the same 32-byte record, `protocol_version` 2,
naming the stream or, for a checkpoint, the snapshot. A refused data frame drops
the stream; later frames for it are refused as unknown but consumed, so the
connection stays at a frame boundary. A stream still open when its connection
closes is abandoned and counted (`streams_abandoned`).

The browser writer reports each artifact ID exactly once: a whole frame's ACK, a
stream's end ACK or its first refusal, a checkpoint's ACK under the snapshot ID.
An abort is silent. After a refusal the writer drops that stream's remaining
frames. Losing the connection reports every open stream as `io_error`.

## Limits and backpressure

No artifact is too large and no session store runs out of budget. What is
bounded is memory in flight and free disk:

- 32 MiB in-flight pool for everything the browser has queued: response tees,
  request content, header blocks and renderer content. A stream holds its
  pending data frame of at most 64 KiB plus frames the writer has not yet sent;
  each frame returns its share when the writer drops it. The pool bounds bytes
  in flight, not bodies, and a declared Content-Length reserves nothing. It is
  the writer queue's only bound; end, abort and checkpoint frames always queue
  so an admitted stream can be closed. Streams stop at three quarters of the
  pool, leaving the rest for content that already arrived whole, and wait
  until a sixteenth of the pool drains below that mark;
- 256 MiB renderer credit for the content a renderer sent that the browser
  still holds: compiled script and stack script sources, Wasm modules, runtime
  buffers and Canvas images ([native compiled scripts](../../protocol/native-compiled-scripts-v3.md#limits));
- the receiver's free-disk reserve, 4 GiB by default
  ([disk reserve](../../services/artifact-receiver/README.md#disk-reserve));
- 2 MiB source URL, url::kMaxURLChars, the longest URL Chromium carries
  between processes;
- 255-byte MIME type;
- 64 KiB streaming copy, hashing and stream data chunk;
- 2 MiB per UI content response unless the reader asks for a longer range.

No artifact content has a size limit: network bodies, compiled script and
stack script sources, Wasm modules and the modules Wasm observations carry,
runtime buffers and Canvas images are all kept whole. Renderer content larger
than one chunk streams from the renderer's buffer as the pool drains.

The receiver validates declared sizes before it allocates metadata or reads
content. Content is streamed to a temporary file while SHA-256 is computed, so
receiver memory does not scale with artifact size. A completed temporary file
is atomically renamed into the blob directory. The manifest is published only
after the blob is durable enough for the local development contract.

When the receiver refuses a frame, for invalid metadata, a sensitive artifact
it may not keep, a conflict or the disk reserve, it increments a visible
status counter. It does not truncate original evidence. The
browser-process bridge must treat rejection as artifact-unavailable evidence
and emit a small gap or failure event through the normal event path.

After a header passes validation and matches the authenticated session, its URL
and MIME type lengths are bounded and its content may be any length. Socket mode then reads through the rest of a
rejected frame, at any declared size and without holding it, before
acknowledging, so the connection stays at a frame boundary and carries the next
frame. An invalid header, a session mismatch or a truncated stream leaves the
stream unsynchronized; the receiver acknowledges and
closes that connection, then keeps listening for a reconnect. The
standard-input receiver stops after any rejected frame, because without an
acknowledgment its exit status is the producer's only signal. The live session
supervisor stops the listener explicitly when the browser session ends, and the
listener path is the UI's artifact-channel health signal while the session is
running.

The browser writer's lifecycle is explicit: connected, reconnecting, lost,
stopping or idle. A rejection acknowledgment keeps the connection. A failed
connection is replaced within five attempts over about three seconds. During
those attempts, new transfers wait in the queue, bounded by the in-flight pool,
and capture admission stays open. Before writing a frame, the writer replaces an idle
connection the receiver has already closed. If a send fails, the writer reads an
acknowledgment the receiver wrote before closing, so the real status is
recorded instead of an I/O error. When reconnection fails, every queued transfer
is reported as `artifact_capture_failed` with `io_error`, and the browser emits
one `artifact_channel_lost` gap. Capture admission refuses artifacts from then
on, and that gap marks where they stop.

### Throughput

The writer sends one frame and waits for its acknowledgment before the next,
so each 64 KiB data frame costs one round trip plus the receiver's work on it,
and a stream that outruns that waits on the pool. Two choices keep the round
trip short without a limit on what is captured:

- Both ends ask for 1 MiB socket buffers. macOS starts a local stream socket
  with 8 KiB, which would split each frame into eight writes, each waking both
  processes. The pool still charges every byte until its acknowledgment, so the
  buffers add no memory it does not bound.
- The receiver hashes with the ARMv8 SHA-256 instructions every Apple silicon
  processor has, about 22 microseconds per 64 KiB frame instead of about 258
  with the portable rounds, which other processors still use.

Measured on an Apple M5 Pro with loopback fixtures, a content session keeps
96 MiB responses at about 300 MiB/s, where the same Brave without a session
reads them at about 480 MiB/s, and the browser process grows by about 30 MiB,
the pool. The receiver is then idle most of the time: what remains is the
round trip itself. Sending data frames before earlier ones are acknowledged
would shorten it further, at the cost of reporting refusals that arrive after
later frames already left.

## Storage layout

```text
artifacts/
  manifest.jsonl
  blobs/
    <lowercase-sha256>.bin
```

Blob names are derived only from the receiver-computed digest. Original bytes
are never overwritten. A manifest record contains protocol version,
correlation IDs, kind, URL, MIME type, byte size, digest, sensitive flag, and a
store-relative content path. The record of a script or module that was
[cut short](../../protocol/native-network-v3.md#scripts-and-modules-cut-short)
ends with its `completion` (`aborted`, `cancelled` or `unobserved`); any other
record has no such field, and one that has it is malformed. New records also include execution context and
capture origin while the reader remains backward-compatible with older version
1 records. The UI API removes `content_path` from catalog responses and
resolves it beneath the configured store before reading.

Identical bytes may share one content-addressed blob. Artifact identifiers are
still unique and immutable. The store has no size, count or manifest limit;
only the [disk reserve](../../services/artifact-receiver/README.md#disk-reserve)
stops it. The receiver keeps 8 bytes per loaded identifier for constant-time
duplicate checks. Live stores use mode-0700 directories and mode-0600 evidence
files. Only the receiver writes the manifest, and it accepts one browser
connection at a time.

## Sensitive content

Project-wide authorization, capture, and privacy rules are in
[`SAFETY.md`](../../SAFETY.md). This section describes the artifact channel's
specific enforcement contract.

Response bodies, request bodies, full request targets, request and response
header blocks, cookie lists and Canvas data URLs require both controls:

1. the frame kind is one of those and its sensitive flag is set;
2. the receiver was started with `--allow-sensitive` for that authorized
   session.

The default receiver rejects all of them. The live launcher enables the
receiver policy when Canvas images or request content are on, as both are by
default; `REB_CAPTURE_CANVAS_IMAGES=0` and `REB_CAPTURE_REQUEST_CONTENT=0`
turn them off. A `request_body` or `request_target`
artifact must use the `network_request` origin, name its creator record and
carry no execution context; see [Native network v2](../../protocol/native-network-v2.md). A
`response_body` artifact uses the `network_response` origin and is created by
its `response_started` record. A `websocket_messages` artifact uses the
`websocket` origin and is sensitive when its log holds what the messages say. A
session without request content stores the same log without them, and that one is
not marked, so a receiver without the policy keeps it
([native WebSocket records](../../protocol/native-websocket-v1.md#the-message-log)).
JavaScript,
WASM, and source maps cannot be mislabeled as sensitive content. Header blocks
and cookie lists hold credentials as the browser sent them: the store is not
masked ([network v3](../../protocol/native-network-v3.md)).

## UI safety

The catalog endpoint returns metadata only. The content endpoint always uses
`application/octet-stream`, `Content-Disposition: attachment`, `nosniff`, and a
sandbox content-security policy. The Sources workspace reads a file whole,
mounts only the lines in view, displays WASM as hex, and creates DOM text nodes. Captured HTML
or JavaScript never enters an HTML parsing or execution sink.

The Sources workspace follows a familiar source-browser organization: Captured
navigator with frame, group, origin and directory levels, editor tabs, line numbers, open-file and
find shortcuts, a readable derived view, and a details side pane. It reads only
the immutable artifact store; there is no live script catalog, debugger or
runtime state. Wasm modules and native guest bytecode buffers display as an
inert hex view of their retained bytes.

A response body becomes a stored JavaScript artifact only when the network tee
classifies it as a script resource or a JavaScript MIME type. `application/wasm`
and the compile, module, and instantiate hooks store Wasm, often under a
synthetic `wasm://` URL, without copying the surrounding loader script. In
content sessions the same tee stores every other kept response as a sensitive
`response_body` artifact ([native network v3](../../protocol/native-network-v3.md));
otherwise those bodies, and generated source that misses the allocating-script
hook, are absent from the manifest. `chrome://` script
responses can still be stored; they are browser-UI noise, not a challenge
loader. The VM workspace's **Session sources** lists the stored artifacts of
the same session as correlation. It does not supply a guest position.

## Failure and recovery behavior

- Partial header or metadata: reject as invalid and publish nothing.
- Partial content: remove the temporary file and publish nothing.
- SHA-256 mismatch: remove the temporary file and publish nothing.
- Stream refused, aborted, mismatched at its end, or open when its connection
  closes: remove its temporary file and publish nothing beyond any accepted
  checkpoint.
- Duplicate artifact ID: reject without changing the original manifest entry.
- Authenticated session mismatch: reject the frame and close the connection.
- Less free disk than the reserve: reject with `disk_reserve` and publish
  nothing; later artifacts are accepted once space returns.
- Blob commit failure: report I/O failure and publish nothing.
- Manifest failure after blob commit: roll the manifest back to the last
  acknowledged record, then remove the blob this frame created. If the rollback
  fails, keep the blob, which the record may name, count it, and stop accepting
  for the rest of the run. A later maintenance pass may remove unreferenced
  blobs, but capture never guesses or rewrites provenance.
- Restart recovery: cut back a final record without its newline, which only an
  interrupted append leaves and which was never acknowledged, and report the
  removed byte count. Reject malformed, duplicate, or mixed-session manifest
  records before accepting new evidence.
- Damaged manifest: see below.

### A session whose manifest is damaged

It still opens, and nothing has to be repaired first. Events, Traffic rows,
traces and a recording do not depend on the manifest, and every artifact whose
own record is intact is read as usual:

| Damage | What is lost |
| --- | --- |
| A line that is no valid record | The artifacts it named: reading one answers 404 and names the bytes of the line |
| Two records with one artifact ID | That artifact: reading it answers 500 `artifact_integrity`, because either record could be the true one |
| The end is cut off | The artifacts of the missing records. A last line cut off in its middle is named, too |
| The file is empty or gone | Every artifact |

A request whose headers or body are among them keeps its row, and says that the
artifact is missing. The session summary names a damaged line as
`artifact_manifest_damaged`, and the
[completeness verdict](../../protocol/capture-completeness-v1.md) is never
complete: missing records are a loss, a damaged line leaves it unproven. An
evidence package that selects an artifact is refused, whichever one it is,
because a package vouches for the whole manifest. The backend never changes the
file. A receiver started on such a store refuses a bad or repeated line and
changes nothing, but cuts off an unfinished last line, as after any restart.

There is no command that rebuilds a manifest, because it would have to guess. The
blobs are named by their SHA-256, and the events tie most artifact IDs to one,
but some facts stand nowhere else: the URL of every compiled script, stack script
and Wasm module, and which blob a runtime buffer or a Canvas image is. In six
recorded sessions that was 1,084 of 3,188 artifacts. A version 1 record also has
no way to say that it was rebuilt, or that its URL is not known. The blobs stay
in `blobs/`, so a script can still be found there by its text.

## Validation

`make e2e` exercises the deterministic artifact producer and receiver path,
checks the manifest and analysis output, and validates the event store. The
native build check and compile gate cover the receiver and producer binaries.
`tests/artifact_test.cpp` covers interleaved streams, checkpoints, deferred
creators, refusals at a frame boundary and abandonment.
`make native-artifact-capture-check` replays the browser sinks' streams through
the production receiver, drives the production receiver socket with version 2
frames, and runs the production writer's stream reporting against it.
