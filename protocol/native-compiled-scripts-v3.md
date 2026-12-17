# Native compiled scripts v3

Every script V8 compiles, or tries to compile, in a capture session gets one
`script_compiled` record, whether or not the page's CSP checks eval, and in
document, dedicated worker, shared worker and service worker isolates. The
record names the outcome, the V8 script when there is one, the realm it
compiled for, which feature handed V8 the text, and for `eval`, `Function` and
a script another script started, the script and position that created it.

This replaces capture inside Blink's code generation callback. V8 returns from
`Compiler::ValidateDynamicCompilationSource` before that callback unless the
context disallows code generation from strings, which Blink only does when CSP
or Trusted Types is checking eval. On every other page `eval` left no evidence.

Version 3 adds compiles that did not produce a script (a syntax error, a
refusal by CSP or Trusted Types), where the text came from, the world, the
request that fetched a classic script, and the facts that make a stored text
exactly what V8 saw. Versions 1 and 2 stay readable.

## Producer

V8 patch `0018` adds `v8::Isolate::SetCompiledScriptCallback`. It reports after
each successful compile from `ScriptCompiler::CompileUnboundInternal`, the
streaming path, `ScriptCompiler::CompileFunction` and
`Compiler::GetFunctionFromEval`, so code cache consumers and background
compiles are included. An eval compilation cache hit is reported again with the
cached script's ID. Debug-evaluate is skipped: it is the researcher's own
expression. Chromium patch `0037` installs the callback in
`V8Initializer::InitializeV8Common`, which runs for every isolate.

V8 patch `0027` reports the same four paths when they fail and the places that
refuse a string before compiling it (`eval`, the global `eval` builtin, the
`Function` constructors, an object argument the embedder refuses before the
whole function text exists, and ShadowRealm evaluation). A failure carries
`CompiledScriptOutcome` and no script ID. V8 clears and restores the pending
exception around the callback, and does not report while it is terminating.
A parse error is a `SyntaxError` of whichever realm owns the `Function` that
parsed, so it is told apart from other failures by the error's own
constructor, not the realm the embedder named. A script too long for a V8
string never reaches V8: Blink records that failure itself, before it throws
"Source file too large.", with the whole text.

The enabled callback is one atomic load. With capture off V8 creates no handle
and Blink converts no string. The callback runs no JavaScript and never waits.

## WebAssembly modules

Every set of bytes V8 is handed as a WebAssembly module gets one record of
kind 6 `wasm_module`, whatever became of it: compiled, refused by the
embedder's policy, not a valid module, a failed call, an aborted stream, or
only validated. The bytes are the record's "source": the digest is over the
bytes, the length is in bytes, and a module has no lone surrogates.

V8 patch `0027` reports at the one place every module object is created,
`WasmEngine::GetOrCreateScript`, and at every place a call ends without one.
It does not decide whether an embedder already has the bytes, because only the
embedder knows whether it kept them: each module object is reported, including
a second `new WebAssembly.Module` of bytes the isolate already holds, a second
frame's `WebAssembly.compile` of the same module, and a module imported
twice. The record carries the module's V8 script ID, the same for a module
that is still live, so the second load is tied to the first. The renderer
sends the bytes once and every later record names that retention as
`duplicate`, so a second load costs a record and no bytes. A complete recording
sends them every time, as it does for JavaScript.

The sources of a report:

| Where V8 reports | Outcome |
| --- | --- |
| A module object is made (`GetOrCreateScript`) | `compiled`, with the script ID |
| Bytes that do not decode or validate, or a compile that fails after decoding, on the synchronous and asynchronous paths | `invalid`, with V8's error |
| The embedder's `AllowWasmCodeGeneration` refusal (CSP), before V8 reads the bytes | `blocked`; V8 reads the call's bytes argument for the report |
| An imports or options argument that is refused or throws | `failed` |
| A stream the embedder aborted before the module was whole | `failed`, with the bytes received so far |
| `WebAssembly.validate` | `validated` or `invalid`; no module object is made |
| `compileStreaming` refused by the policy | `blocked` with no bytes: they arrive with a response the call never read |

A call whose first argument is not a buffer carries no module, so nothing is
reported for it. V8 asks the embedder whether it is recording before it reads a
bytes argument, copies anything or builds a message, so a session that records
nothing pays two atomic loads per module. The callback runs no JavaScript and
holds a pending exception across the call.

The record's origin names how V8 came by the bytes, and the browser stores that
as the artifact's capture origin:

| V8 origin | Record origin | Capture origin | Meaning |
| --- | ---: | --- | --- |
| `kCompile` | 7 `webassembly_compile` | `webassembly_compile` | `WebAssembly.compile` |
| `kModule` | 8 `webassembly_module` | `webassembly_module` | `new WebAssembly.Module` |
| `kInstantiate` | 9 `webassembly_instantiate` | `webassembly_instantiate` | `WebAssembly.instantiate` with bytes |
| `kStreaming` | 10 `webassembly_streaming` | `webassembly_streaming` | `compileStreaming` and `instantiateStreaming` |
| `kEmbedderCompile` | 11 `webassembly_embedder_compile` | `webassembly_embedder_compile` | A compile the embedder started, such as a `.wasm` module import |
| `kImported` | 12 `webassembly_imported` | `webassembly_imported` | A module another isolate made, received by structured clone or IndexedDB |
| `kDeserialized` | 13 `webassembly_deserialized` | `webassembly_deserialized` | A module object rebuilt from a compiled code cache |
| `kValidate` | 14 `webassembly_validate` | `webassembly_validate` | `WebAssembly.validate` |

A module's bytes are kept without the content opt-in, as they always were:
they are the module V8 loaded, not a page's data. When V8 gave an error text,
the renderer sends it as a `wasm_error` artifact whose `creator_event_id` is
the record, and sets flag bit 6. The text is V8's own wording, so it holds
nothing of the page's. It is kept against the same credit as other artifacts,
and when it is not sent the browser's `artifact_capture_failed` record names
`wasm_error_text_backlog` or `wasm_error_text_not_delivered` with the record as
its parent.

The callback fires once a context is entered, so a module created with no
context entered, which no page can cause, is not reported. An aborted stream
that received no bytes is not reported either: V8 held no module.

## Record

`script_compiled` is event type 51, category `artifact`, `artifact_id`,
`request_id` 0, `frame_id` 0 for a worker. Payload 128 bytes, little endian:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | payload version, `3` (`1` and `2` in older stores) |
| 2 | 2 | payload size, `128` |
| 4 | 1 | kind |
| 5 | 1 | retention |
| 6 | 1 | outcome, `0` in versions 1 and 2 |
| 7 | 1 | origin, `0` in versions 1 and 2 |
| 8 | 4 | V8 script ID, nonzero exactly when the outcome is 0 |
| 12 | 4 | start line in its document or resource, 0-based |
| 16 | 4 | start column, 0-based |
| 20 | 4 | creator V8 script ID, 0 when none |
| 24 | 8 | execution context ID of the script's realm, nonzero |
| 32 | 8 | source length in UTF-8 bytes |
| 40 | 32 | SHA-256 of the UTF-8 source, zero for retention 7 (and 6 in version 1) |
| 72 | 4 | creator position, 0 when there is no creator |
| 76 | 4 | world ID, `0xFFFFFFFF` when not known (version 3) |
| 80 | 8 | request ID of the fetch, only for origin 1 (version 3) |
| 88 | 4 | flags (version 3) |
| 92 | 4 | lone surrogate count (version 3) |
| 96 | 4 | index of the first lone surrogate, in UTF-16 units (version 3) |
| 100 | 28 | handler attribute name, UTF-8, NUL padded (version 3) |

Bytes 6 and 7 were reserved zero in versions 1 and 2, which is why a version 3
reader and a version 2 reader agree on every older record: a zero outcome and a
zero origin mean what version 2 meant.

| Kind | Meaning |
| ---: | --- |
| 1 `script` | Classic script: external, inline, inserted, `setTimeout(string)`, `javascript:` |
| 2 `module` | JavaScript module |
| 3 `function` | Compiled function body, such as an inline event handler |
| 4 `eval` | Direct or indirect `eval` |
| 5 `function_constructor` | `Function`, `GeneratorFunction` or `AsyncFunction` |
| 6 `wasm_module` | A WebAssembly module's bytes, the record's source (version 3) |

A V8 script ID is unique within one isolate. Read it with the record's process,
thread and execution context. The execution context ID is the fold of the
frame's or worker's token, so a worker has an identity even with frame 0.

### Outcome

| Value | Meaning |
| ---: | --- |
| 0 `compiled` | A script exists and the record names it |
| 1 `syntax_error` | The source did not parse; the page got a `SyntaxError` |
| 2 `blocked` | The context's code generation policy refused the string (CSP, Trusted Types) |
| 3 `failed` | Anything else that threw during the compile, such as a stack overflow |
| 4 `validated` | A module only: `WebAssembly.validate` accepted the bytes and no module was made |

For a module, outcome 1 is named `invalid` in the decoded record: the bytes did
not decode or validate, or the compile failed after decoding. Outcome 4 is
only valid for a module.

A failed or blocked compile has no script ID, so it is joined by its text
digest, its execution context and its creator. A blocked `eval` or `Function`
whose argument was not a string has no text: retention 7, length 0.

A source that fails to compile is the most useful kind of evidence about what a
page tried to run, so it is stored under the same retention rules as one that
compiled. Every failed or refused compile is a record: a loop that fails the
same compile a million times leaves a million records, each with the creator
script and position that made it, and the text is sent once (the repeats are
retention `duplicate`, and a complete recording sends it each time). A record
refused by a full queue is a counted queue drop, as for any other event. A
script of no text is a record too, with length 0.

### Origin

| Value | Meaning |
| ---: | --- |
| 0 `unknown` | `eval` and `Function` text, which V8 compiles on its own, and records from older stores |
| 1 `fetched` | A script resource a request fetched; kinds 1 and 2 |
| 2 `inline` | Text inside a script element, parser-made or inserted; kinds 1 and 2 |
| 3 `scheduled_string` | A string passed to `setTimeout` or `setInterval`; kind 1 |
| 4 `handler_attribute` | An inline event handler attribute; kind 3 |
| 5 `javascript_url` | A `javascript:` URL; kind 1 |
| 6 `embedder` | Blink's or the browser's own script: extensions, injected scripts, the inspector, and any script whose location Blink does not name; kinds 1 to 3 |
| 7 to 14 | A WebAssembly module's origin, below; kind 6 only |

A script origin is never 7 to 14 and a module's never 0 to 6.

Origin replaces what the old rule guessed from the script name. The renderer
used to treat a source named by its own document's URL as inline. That was
wrong for an inline module when the document URL had a fragment and for a
handler after `pushState`: the name no longer matched and the source was
treated as fetched. Origin is read where Blink hands V8 the text.

### Request and world

For origin 1 and a classic script the request ID is the fetch that loaded it,
the same `request_id` that names the request in the network events. A module is
loaded through the module map and carries no request ID: join it by URL and
digest. The world ID is Blink's `DOMWrapperWorld` ID for the realm the script
compiled in, so a content script or isolated world is told apart from the
page's main world (0).

### Handler attribute

For origin 4 the record names the attribute (`onclick`, `onerror`), and the
flags say what the handler could see: its element, its form owner, the SVG
alias `evt`, or the five-argument `onerror` signature. An attribute name over
28 bytes is cut at a whole character and sets bit 5 (`handler_name_truncated`).

### Lone surrogates

The stored text is exactly what V8 compiled. JavaScript source is UTF-16 and
may hold a lone surrogate, which UTF-8 cannot represent; V8 writes each one as
its own three-byte sequence (`ED A0 80` for U+D800 through `ED BF BF` for
U+DFFF), as [native recording stream](native-recording-stream-v1.md) does for
sources. That is not valid UTF-8, and the digest and source length are over
exactly these bytes, so the original text can be rebuilt from them. A valid
surrogate pair stays one four-byte character. Bit 0 of the flags is set, the
count says how many lone surrogates the text had, and the first index says
where in the UTF-16 text the first one was. Position offsets in other records
are in UTF-16 units of the original.

Readers that decode a stored source as text must not assume valid UTF-8. They
show one U+FFFD for each of these sequences, for display only, and say so
([HTTP API](http-api.md)); the stored bytes, and the digest the read verifies,
are never changed. A name (a script's URL, a handler's attribute) stays valid
UTF-8, with U+FFFD for an unpaired surrogate.

### Flags

| Bit | Meaning |
| ---: | --- |
| 0 | the source held lone surrogates |
| 1 | handler: the element was in scope |
| 2 | handler: the form owner was in scope |
| 3 | handler: the parameter is named `evt` |
| 4 | handler: the `onerror` signature |
| 5 | handler: the attribute name was truncated |
| 6 | module: V8's error text for this outcome was sent as a `wasm_error` artifact |

## Creator

V8 records the function that ran an `eval` or `Function` call in
`Script::eval_from_shared`. The creator position is the UTF-16 offset of the
call in the creator's source, read through `Script::GetEvalPosition`. For direct
`eval` that is the source position of the call. For indirect `eval` and the
`Function` constructors V8 stores the caller's negated bytecode offset, and
`GetEvalPosition` translates it, which can compile source positions for that
one function. A creator of 0 means no JavaScript was running. A chain of nested
`eval`s is followed by repeating the join on each creator ID.

A failed or refused `eval` or `Function` has a creator too, though it made no
script: V8 reads the topmost JavaScript frame, which is the caller even when the
call is the `Function` builtin's own frame. A direct `eval`, failed or refused,
carries the call's source position that V8 passes the compiler; a frame's
bytecode offset cannot give it, because V8 resolves a direct `eval` before it
records the call position. An indirect `eval` and the `Function` constructor
take the frame's position, as a compiled one does.

In version 3 a script of kinds 1 to 3 compiled while JavaScript is on the stack
(an inserted `<script>`, `setTimeout(string)`, a handler compiled when
`dispatchEvent` runs) has the top frame's script and position as its creator,
whether it compiled or failed. Compiles with no JavaScript running (the parser,
a fetched script's first run) have none. Versions 1 and 2 recorded no creator
for them.

For `new Function` the source is V8's synthesized text,
`(function anonymous(a\n) {\nbody\n})`, so offsets match V8's script and not the
strings the page passed.

## Retention

Every record has exactly one retention value. It is what a reader checks to
learn why bytes are or are not stored.

| Value | Meaning |
| ---: | --- |
| 1 `queued` | Sent as an artifact whose `creator_event_id` is this record |
| 2 `duplicate` | The same digest was already queued on this thread in this configuration |
| 3 `network_fetched` | A response body carries this source; join by SHA-256 |
| 4 `not_permitted` | The session is not content capture |
| 7 `unavailable` | V8 could not provide the text |
| 8 `transfer_backlog` | The renderer's artifact credit was in use; the record, length and digest are kept, the text is not sent |

Every source is hashed, at any length. A module's retention is 1, 2, 7 or 8:
its bytes need no content opt-in, so never 4. Values 5 and 6 are
retired in version 2 and appear only in version 1 records, written by an older
browser:

| Value | Version 1 meaning |
| ---: | --- |
| 5 `budget_spent` | The renderer's 64 MiB source budget for its configuration was spent |
| 6 `too_large` | Over the 16 MiB artifact limit, so not hashed |

Value 8 is invalid in version 1.

A source skips the network when it is origin 1, or origin 0 and named like a
fetch, or a version 2 record that has no script name, is named `blob:`,
`data:` or `about:`, or is named by its own document's URL. In version 3 the
rule is the origin: only a fetched script skips the network, a fetched script
named `blob:`, `data:` or `about:` does not (no network response carries it),
and an inline, scheduled, handler or `javascript:` source never does. A worker's
entry script is fetched. The join by SHA-256 to a response artifact fails, and is
reported as unresolved, when the response was not UTF-8 or had a byte order
mark. Nothing is inferred from a URL.

Sources are stored as `javascript` artifacts. `eval` and `Function` text uses
capture origin 2 `dynamic_javascript`; the rest use 14 `compiled_script`.

### Complete recording

A session started with `complete_recording` keeps every source. The renderer
does not skip a duplicate or a network-fetched source there: the text is
queued whatever the retention class would have claimed, so the record, the
text and the digest never depend on a network body the network service might
not have shown. The only reasons text is not sent in that mode are 7
(`unavailable`) and 8 (`transfer_backlog`). Retention 4 cannot occur there:
complete recording requires content capture.

A record is remembered as stored only after the renderer's transport and the
browser accept it. A record the browser refuses is not remembered, so the next
compile of the same text sends it again, and a refused or lost text is marked:
the browser's `artifact_capture_failed` record names the failure with the
compiled script record as its parent.

### Sensitive capture

Retained text is page content that no response body carried, so it needs content
capture (`--reb-capture-request-content`), the same opt-in as request bodies. The
record's digest, length and lineage do not. The renderer reports
`not_permitted`, and the browser independently refuses both capture origins
outside content capture with `script_source_capture_disabled`.

## Limits

No source is too large and no session runs out of source. What bounds memory
is how much the browser has not yet copied out:

| Bound | Value | Why |
| --- | --- | --- |
| Renderer artifact credit | 256 MiB | Sources, Wasm modules, runtime buffers and Canvas images sent to the browser that it still holds |
| Remembered scripts per thread | 4,096 | Direct-mapped: a collision repeats a record, never loses one |
| Remembered digests per thread | 4,096 | Same; a collision stores the bytes again and the store dedupes them |

A compiling thread cannot wait for the browser, so each source the renderer
sends is charged to a credit shared by everything it sends as an artifact
(`kNativeRendererArtifactCreditBytes`): compiled script and stack script
sources, Wasm modules and the modules Wasm observations and guest captures
carry, runtime buffers with their allocating script's source, and Canvas
images. Each names its own backlog: a stack script's identity sets
`source_backlog` ([native network v3](native-network-v3.md)), a Wasm
observation fills its sequence slot with `native_wasm_module_backlog` through
v0.6.0 and, from the next paired Brave build, is counted with its window's
refusals and named once per stream and window
(`native_wasm_dispatch_module_backlog` and the other streams'
`_module_backlog` gaps in [native Wasm dispatch](native-wasm-dispatch-v1.md)),
and a runtime buffer or Canvas image records `runtime_typed_array_backlog` or
`canvas_data_url_backlog`. The browser streams a source
over 64 KiB from the renderer's buffer through its 32 MiB in-flight pool, and
gives the credit back when it no longer holds that buffer: after the whole copy
is queued, after the last stream frame is queued, or when the content is
refused, ended by a new configuration or lost with the channel. The renderer
counts that release on its main thread, so while that thread runs one long
task the credit given back is not available again until the task yields
([native Wasm dispatch](native-wasm-dispatch-v1.md#producer-and-identity)).
A source larger than the credit is sent when nothing else is waiting. While the credit is in
use a source is `transfer_backlog`: its record, length and digest are kept, and
the first one on a thread in a configuration also emits one named
`artifact_capture_failed` record, `compiled_script_source_backlog`. A Wasm
module refused the same way emits `wasm_module_backlog` for each module. A
source is never truncated: it is sent whole, or recorded as not sent. Making a
complete recording wait for that credit instead of recording the backlog is the
transport's work, not this record's: this contract only guarantees that a
source not sent says so.

Hashing runs on the compiling thread and reads the text from V8 in chunks of
4,096 UTF-16 units, so it takes constant memory however long the text is. A
script V8 compiled is hashed once; a failed or refused compile has no script ID
to skip it by, so it is hashed on every compile, in time linear in the source.
That is the cost of recording every failure with its exact digest: a cheap key
could miss that two texts differ, so none is used in its place. The text is
copied out of V8 only when it is going to be sent: a refused compile of a very
long string costs a pass over it and never a copy, and when it is sent the
transport copies it once into shared memory. A script too long for a V8 string
is read the same way from Blink's own string. Tables are allocated on first use
during capture and reset by a new configuration. The credit is not reset by a
configuration: it counts memory, not a session. A record refused by a full
queue counts as a queue drop, charges no credit and queues no source.

## Join and missing text

The backend stores nothing about a compiled script beyond this record and the
artifact it points at. To answer "is the text of every script in this session
here" it joins each record's digest to the stored artifacts and to the response
bodies by SHA-256, and names the cause when it is not:

| Cause | Meaning |
| --- | --- |
| `not_permitted` | The session was not content capture |
| `transfer_backlog` | The renderer's credit was in use when the compile ran |
| `unavailable` | V8 could not provide the text |
| `network_body_missing` | Retention 3, and no response body has this digest |
| `queued_text_missing` | Retention 1 or 2 and no artifact has this digest |

The session summary's `script_sources` reports the counts by kind, outcome,
origin and retention, the join's result and how many digests it checked
([HTTP API](http-api.md)). The join looks a digest up in the session's stored
sources and response bodies, so a text found only as a body says so
(`network_body`). It cannot match a body whose bytes are not V8's UTF-8 text
(a byte order mark, or a charset other than UTF-8), which is why
`network_body_missing` lists that among its causes.

An event page decodes each record as `compiled_script`, and a stored source's
`creator_event_id` names the record that sent it, so
`get_artifacts` then `get_events` joins the text to its outcome, origin and
creator. A `creator_event_id` is a renderer record's sequence number, so it is
read with the renderer's process and never alone: the browser's own events have
sequences of their own. The browser's `artifact_captured` and
`artifact_capture_failed` events for a source, a Wasm module, its error text, a
typed array or a Canvas image created in a renderer carry that record as
`parent_event_id` and the renderer as `initiator_process_id`, and a reader
that follows an artifact to its record looks the record up by that pair. The
network origins (`network_response`, `network_request`) name the browser's own
request event instead. `get_source_facts` analyses the text itself and carries no compile
record.

## Validation

`IsValidScriptCompiled` in `include/reb/compiled_script.hpp`, the backend's
decoder and `tools/validate-evidence-store.py` enforce the same rules, which
include the module rules above and that a lone surrogate count and its first
index fit the source length and a world ID is `0xFFFFFFFF` or at most
`0x7FFFFFFF`; the Python validator was checked against the C++ one on 60,000
mutated payloads. V8 tests
`RebNativeCompiledScript*` run in the `native-v8-runtime` workflow,
`make native-probe-admission-check` covers the sink, and
`make native-artifact-capture-check` covers the browser refusal.
`make compiled-script-capture-check` drives a real capture browser through every
case above and needs a Brave built from this source.

## What this does not record

- A script Blink refuses before it asks V8 to compile it: a classic `<script>`
  its CSP blocks, a scheduled string (`setTimeout("...")`) its CSP check
  refuses, a `javascript:` URL it blocks. V8 never saw that text, so there is
  no compile to record. The CSP violation report is the evidence; this record
  is not claimed to cover it.
- Whether V8 consumed a code cache built from different text, in a session that
  is not a complete recording. The record's digest is of the text V8 compiled,
  and V8 checks a cache against the source length and flags, not its hash. A
  session started with `complete_recording` passes V8's
  `--code-cache-source-hash-sha256`, which makes it check the hash, so there a
  script that ran from a cache ran the text its record digests.
- A call whose argument is not a buffer, which carries no module, and a
  stream the embedder aborted before it received a byte. V8 held nothing.
- A failed compile whose source the page gave to a non-V8 path, such as a worker
  that was refused before it started.
- The bodies of scripts loaded by a path the network service does not see
  (service worker cache, `file:`, extension schemes) are only here when V8
  compiled them: the compiled text is the evidence. See the transport lane for
  the rest.
