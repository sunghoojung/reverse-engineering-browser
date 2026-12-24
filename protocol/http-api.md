# Origin Trace HTTP API

[`openapi.json`](openapi.json) describes the Rust loopback backend in
`apps/origin-trace-backend`, including the [native console](native-console-v2.md)
state and action routes, whose records [v4](native-console-v4.md) carries whole, and the
[live Wasm instance commands](live-wasm-instance-v1.md). Those commands are
confirmed reads, writes, and calls on an already attached instance. They do
not restore the retired `/api/debugger` routes. Without a command peer they
report the command unavailable and invent no memory bytes or return values.
The [pausing debugger](native-debugger-pause-v1.md) routes
(`/api/native-debugger`, `/api/native-debugger/actions`) are the project's
own socket to an in-process inspector session, not CDP, and serve only a
session started with the `native_debugger` experiment; any other session
reports them unsupported and refuses each action with 503 before anything is
sent.
It is OpenAPI 3.1 with JSON Schema 2020-12. Stable `operationId` values drive the
included Rust CLI. The routes and stored evidence contracts are unchanged by
the implementation migration.

## Start and call it

From the repository root, `make ui` starts browser development on port 7319.
For an explicitly managed server and machine-readable endpoint discovery:

```sh
apps/origin-trace-backend/target/debug/origin-trace-backend --port 0 --endpoint-file /tmp/reb-api-endpoint
```

Use the printed URL or the endpoint file for **that server**. Live/native
sessions use ephemeral ports and their own endpoint files. Do not assume the
installed app uses port 7319 or start a competing server over its stores.
A session that has ended has no endpoint file; `python3 tools/open-session.py
SESSION_FOLDER` serves it and puts the file back until Ctrl+C.
The endpoint file contains a URL, not an authentication token.

The CLI embeds this specification for operation IDs, routes,
parameters and request-body limits. It requires an explicit local server URL or
endpoint file, so it will not silently target an installed app session:

```sh
apps/origin-trace-backend/target/debug/reb-api list
apps/origin-trace-backend/target/debug/reb-api spec > origin-trace-openapi.json
apps/origin-trace-backend/target/debug/reb-api describe capture_action
apps/origin-trace-backend/target/debug/reb-api describe vm_debugger_action --action step
apps/origin-trace-backend/target/debug/reb-api call get_events \
  --endpoint-file /tmp/reb-api-endpoint --param limit=50 --show-headers
printf '%s' '{"action":"stop"}' | apps/origin-trace-backend/target/debug/reb-api call capture_action \
  --endpoint-file /tmp/reb-api-endpoint --body-file -
apps/origin-trace-backend/target/debug/reb-api call get_artifact_content \
  --endpoint-file /tmp/reb-api-endpoint --param artifact_id=1 \
  --param offset=0 --param limit=2097152 --output artifact-chunk.bin --show-headers
```

Immutable JavaScript lexical facts are available as `get_source_facts`:
`reb-api call get_source_facts --endpoint-file /tmp/reb-api-endpoint
--param session_id=1 --param artifact_id=2`. Both identifiers must match the
stored artifact; no live/URL/derived-source fallback is supported. The whole
artifact is analyzed whatever its size, and the summary reports how many rows
each table holds; `list_source_fact_rows` reads them in pages, filtered by
binding, operation kind, declaration name or an ambiguous operation's
candidates. The optional `region_start_byte`/`region_end_byte` pair narrows
analysis to the innermost callable body containing that original byte range.
See [JavaScript source facts v2](javascript-source-facts-v2.md) for exact-byte
ranges, row pages, caching, `coverage.analyzed_range`, and partial/unavailable
coverage semantics.

`get_source_format` returns the same exact JavaScript artifact, or JavaScript or
JSON body, laid out like Prettier, with only whitespace changed: `reb-api call
get_source_format --endpoint-file /tmp/reb-api-endpoint --param session_id=1
--param artifact_id=2`. Add `start_line` and `line_count` to read one window of
a large layout; `anchors` map whole 1,000-line windows to original offsets. It
runs the contained formatter worker, so it is listed only with
`--allow-effects`, and MCP refuses a request or response body. See
[Source format v2](source-format-v2.md).

`spec` prints the complete embedded OpenAPI document for validators and client
generators without contacting a server. `describe` is an operation-detail
document rather than a complete OpenAPI document. It includes the referenced
component schemas, so every local `$ref`
resolves within its JSON output. `--action NAME` narrows a multiplexed request
to that action and its mapped success response when an action-result mapping
exists. The operation's body-size limit and other extensions remain visible.
Action descriptions also expose `x-reb-selected-action-execution` alongside the
unchanged operation-level `x-reb-execution` common guards. Read both together.

`call` accepts repeated `--param NAME=VALUE` for the operation's documented
path, query and header parameters, including `If-None-Match`. POST bodies come
from a JSON object file or stdin, not a command-line JSON argument. The CLI
preflights parameter names, required values, object bodies and encoded body
size; the server remains authoritative for schema and runtime validation.
Successful JSON is printed to stdout without a wrapper. A 304 produces no
stdout body; `--show-headers` prints status, ETag and other response headers to
stderr. HTTP errors exit nonzero and show the server's error text. Binary
content requires `--output PATH` (or explicit `--output -` for stdout), and a
file path is never overwritten: an existing path is refused before any request
is sent, exiting 2. JSON also accepts optional `--output`; file publication
uses a synced mode-0600 temporary and atomic no-clobber persistence, which
still refuses a file created while the request ran. A successful body of any
size streams into that temporary, or for stdout into an unnamed private file,
and is published only once it is complete and, unless binary, valid JSON; the
printed form is reindented as it streams. Memory stays constant: a 477 MB VM
analysis document saves in about 2 s within 20 MB.
Exported evidence packages must validate before publication. The CLI does not provide additional permissions
on its own.

## OpenAPI MCP projection

The same-machine wrapper defaults to `~/.config/origin-trace/reb-api.endpoint`
and `--require-live`; live launchers publish it, not idle/demo backends. Each
MCP reconnect resolves the file anew. The current connection fails closed if
the file changes or a live backend's `Health.instance_id` changes, rather than
retargeting pending calls. MCP sends `X-REB-Expected-Instance` with the startup
health identity on tool requests; the backend rejects a nonmatching or duplicate
supplied precondition with HTTP 409 `state_conflict` before body processing or
dispatch. Existing API clients that omit the header remain supported.
A backend holds the endpoint file it published until it exits, so an endpoint
file that no running backend holds is stale, as a killed backend leaves it, and
MCP refuses it before any request.
This closes replacement at the same port between health and action. It is not
an authentication token, permission grant, or a document-generation selector;
existing action-specific target/document ownership checks remain required. A
legacy backend without a health identity cannot use `--require-live`.
Live mode requires `capture_mode=live` and `broker_connected=true` (the native
capture broker is connected) before advertising tools and before valid tool
dispatch. The retired `debugger_state` field is always `unavailable` and is not
consulted.
Diagnostics name the loopback endpoint and allowlisted states, never the health
body's evidence paths. Explicit stored-evidence connections can omit the live
requirement. See [connection and restart behavior](../docs/development/local-coding-agents.md#select-the-endpoint).

`x-reb-mcp` in this specification is the only MCP contract. `reb-api mcp` reads
that extension and serves operation IDs as stdio tools. It does not add an HTTP
route. The single tool that is not an operation, `start_live_session`, is
declared in `x-reb-mcp.session_start`; see
[live session control](#live-session-control). A client supplies the same loopback root as `call`, through `--base-url`
or `--endpoint-file`.

```sh
reb-api mcp --endpoint-file /tmp/reb-api-endpoint
reb-api mcp --session-dir /absolute/path/to/one-selected-session
reb-api mcp --endpoint-file /tmp/reb-api-endpoint --allow-effects
```

Pass exactly one of `--base-url`, `--endpoint-file`, or `--session-dir`.
`--session-dir` reads `research-ui.endpoint` from that directory and does not
search for a newer session. A native UI URL that includes a query is rejected
and is not echoed. Before the server reads stdio, it requests `/api/health` on
the selected loopback root and exits unless the JSON `status` is `ok`. The
health document names local store paths, so it is not printed. This check is
reachability. It does not identify a capture or authorize a tool call.
[`scripts/reb-api-mcp.sh`](../scripts/reb-api-mcp.sh) is the client launcher.
It execs this command and does not add a server. Cursor, Codex, Claude Code,
Grok Bot, and T3 Code settings are in the
[local coding-agent guide](../docs/development/local-coding-agents.md).

The default tool list is the read-only projection used by `list --json`,
without the content reads below.

### Withheld content

Without `--allow-content`, no result returns captured content, whatever its
size and whichever other flags are set: source, bytecode, module bytes,
disassembly, bodies, header and cookie values, page text, or a number, digest,
position or preview from which one of them can be rebuilt. Rows, identifiers,
names, counts, offsets and URLs stay. `--omit-content` states this default and
is refused beside `--allow-content`.

The contract says what each field is, so a field is judged where it stands and
not by its name (`x-reb-mcp.withheld_content`):

| Field | Without `--allow-content` |
| --- | --- |
| `x-reb-content: true` | `{"omitted":"content"}`, with no length or digest: a short value can be found from either |
| `x-reb-content: false` | Returned whole: the text is this program's or the caller's own, such as a check's `message`. A `true` below it still applies |
| A value its schema lists in `enum` or `const` | Returned: it is a label, such as `source: browser` |
| Any other string | Returned up to `summary_string_chars` (160) with no control character; a longer one is `{"omitted":"string","chars":...,"bytes":...}`. A `data:` or `javascript:` URL is the document itself, so it is withheld at any length |
| No mark, and a name that reads as content (`text`, `body`, `source`, `code`, `value`, `hex` and similar) | Withheld. A unit test refuses such a field until the contract marks it |

A question can say what content holds as well as an answer can. A parameter the
contract marks `x-reb-content: true` searches captured content, such as `q` of
`get_websocket_messages`, and a call that passes it without `--allow-content` is
refused before any request.

A new operation must mark its fields. `mcp_stdio::content_boundary` plants one
secret in every kind of stored content, calls every tool listed without
`--allow-content`, and fails when an answer holds it as text, hex, base64 or
numbers.

What stays readable can still say something about the content. Names a page
chose (functions, exports, properties) and URLs of up to 160 characters, query
included, are returned at every level, and so are an artifact's `sha256` and
`byte_size`, from which a very short body can be guessed. A recording read
gives the branches a program took, and for a dispatcher the table index or
`switch` case that chose each handler (`selected_by`), so the order in which an
interpreter ran its opcodes can be read. Where they stand in its bytecode, their
operands and the bytes themselves cannot.

### Permission levels and content reads

`--permission read-only|ask|auto|full` is one ordered level in place of the
individual flags. `x-reb-mcp.permission.levels` names the flags each level
stands for, and the server applies exactly those:

| Level | Stands for | Lists |
| --- | --- | --- |
| `read-only` | `--omit-content` | The read-only projection, content withheld |
| `ask` | `--allow-effects --omit-content` | Also every effectful operation except `run_wasm_function`, which is a content read (`full` only) |
| `auto` | `--allow-effects --omit-content` | The same as `ask`; whether a person approves each call is the client's setting |
| `full` | `--allow-effects --allow-session-start --allow-content` | Also `start_live_session`, `session_action`, the [browser tools](#browser-use) and the content reads, with content in results |

`--permission` cannot be combined with the individual flags, and those flags
keep their meaning without it. `get_session_context` reports the connection's
`mcp_admission` (`permission`, `effects`, `session_start`, `content_reads`,
`content_omitted`), and the initialize instructions end with one sentence for
the level. Allowing session start (`--permission full`, or the legacy
`--allow-session-start`) is the researcher's one consent to what the sessions
capture, so `start_live_session` takes the app's defaults below without
`confirm_sensitive_capture`, which it sets itself. `--allow-sensitive-capture`
from an older configuration is accepted and ignored. None of these flags is
authorization.

A call to a tool the connection does not list is refused before any request,
and the refusal names the flag and the levels that list it.

`x-reb-mcp.content_reads` names the operations whose purpose is captured
content, `get_artifact_text`, `search_artifact_text`, `search_wasm_inspection`,
`get_websocket_message`, `get_recording_function_source`,
`get_recording_values` and `export_requests_har`, the offline Wasm runs
`run_wasm_function`, `get_wasm_runs` and `get_wasm_run_memory`, since running
captured code
discloses what it computes, and `get_browser_screenshot`, whose pixels are
the page. They are listed only
with `--allow-content` (which `full` sets, and which conflicts with
`--omit-content`), and a call without it is refused before any request. With
it, `get_source_format` also lays out request and response bodies. Content is
still read in pages, because no result is larger than the inline limit: see
[artifact text pages](#artifact-text-pages-and-search).

Two operations read a stored artifact only for some arguments, and are refused
before any request for those arguments without `--allow-content`: an analyst
run that names a `selected_artifact`, and a `compare_float32` source of type
`artifact`, whose answer is the artifact's bytes as numbers.

`--allow-effects` also lists the other operations. The flag does not authorize
a target, redact a response, or permit sending captured data to a model
provider. Binary success bodies are refused before a request, because the
projection sets `binary_inline` to false. No result is larger than
`inline_json_limit_bytes` (128 KiB). A larger answer is read in pages or in
parts, and each result says what comes next.

### Several calls in flight

A connection may have several calls in flight, and each answer comes when it is
ready, so a client matches answers by request id. `x-reb-mcp.calls` holds the
numbers and lists of these rules:

- Reads run side by side, `reads_in_flight` (8) of them at a time.
- Calls with effects run one at a time, in the order they were sent. A read does
  not wait for them: send a read that needs what an action did after that
  action is answered.
- `own_order` (the debugger tools) waits only for its own earlier calls, since a
  page that stands in the debugger holds up everything else.
- `at_once` waits for nothing: `native_console_action` `interrupt`,
  `browser_action` `answer_dialog`, `cancel_local_analyst_script`, the VM
  debugger's `pause`, `stop` and `close`, and `session_action` `end`. So an agent
  can stop its own Console command, answer the dialog its click opened, or end
  its session, over the connection that waits.
- `start_live_session` waits for the calls with effects before it, and for the
  reads that have not started. A read in flight ends when the session it reads
  ends. Calls sent after a start, or after `session_action` `end`, wait until
  that is answered.
- A call that still waits when its session ends is answered with that and is
  never sent, neither to the ended session nor to the next one.
- While 256 calls wait (`waiting_calls`), or `message_limit_bytes` of them, the
  next message is read once one of them starts. No call is refused for being one
  too many.

`notifications/cancelled` takes out a call that waits. A call in flight gets no
answer. If it only reads, its request is dropped. If it has effects, it goes on
to its end and the calls behind it wait until then: a Console command runs until
`interrupt`, and a cancelled `end` still ends the session. What a cancelled
Console poll took out of the page comes with the next poll of that document, its
count of dropped messages included. A session whose start was cancelled is ended
once it stands. A client that closes its side of the pipe still gets the answer
of every call.

### Pages and parts of a large answer

A list operation is paged. `x-reb-mcp-page.parameters` names its page size
parameters, and the server lowers them by itself until the page fits, so a call
with no `limit` always returns rows. A page is measured as it is sent, with its
`mcp_page`, so only a page of one row can be cut. Its result carries `mcp_page`:

- `limits`: the page size it was read with, and `lowered_from` when a larger one
  was asked for.
- `next`: the whole arguments of the next page, null at the last row. It pins
  what must not change between pages, such as `through` or `snapshot`, leaves out
  what only the first page needs, such as the `wait_ms` of `get_requests`, and
  asks for the page size of the call, so one large row does not shrink later
  pages.

One row over 64 MiB cannot be read here. The result is then an error that names
the row and the `reb-api call` command that writes it to a file, and `next` goes
on after it.

An answer that is still too large, a single row or an operation without a list,
is cut: `mcp_projection: structural_summary` with `document`, the start of the
answer. In it a cut list is `{count, scalar_counts, rows, part}`, a cut object
`{keys, entries, part}` and a cut text `{bytes, text, part}`. Every GET and every
read-only POST takes a `part` argument, which no request carries: the same
`arguments` with a `part` such as `/results@50` return the rows, entries or text
from there, with `total`, `returned` and `next_part`, null at the end.
Content that is [withheld](#withheld-content) is withheld from the whole answer
first, so neither a page nor a part shows it. `next_step` says how to read on,
and names the parameters that narrow the read. Each part reads the operation
again. `sha256` is of the whole answer, so a part with another `sha256` belongs
to an answer that has changed. An `incomplete` sentence of the answer stays whole
beside `document`.

A call with effects is never repeated to read its answer: a Console poll has
taken its messages out of the page, and an evaluation has run. The connection
keeps the whole answer instead, and the parts of its cut result start with the
answer's name, such as `kept1:/runtime/messages@50`. The same tool with such a
`part` reads from the kept answer and sends nothing, also when a session has
ended since. `x-reb-mcp.kept_answers` says how many answers are kept (16, or 64
MiB of them, and always the newest). An answer that takes the place of an older
one names it, and a part of an answer that is gone is refused.

A VM analysis or a [backend map](#backend-map) of a long session takes longer
than one call may. When its `wait_ms` runs out, the answer says so: see
[VM analysis runs](#vm-analysis-runs).

### Tool schemas and arguments

Each tool `inputSchema` is a closed JSON Schema. Component `$ref` values are
inlined, and OpenAPI extension keywords are omitted, so a client does not need
the components object.

A client reads the whole list before its first call, so the list says each fact
once. The input schemas in it leave out what the type already says, such as the
bounds of a 64-bit number, and what the instructions say for every tool. A long
operation or parameter has a shorter text in `x-reb-mcp.list`, and a versioned
request document, such as an evidence package, is named there and not spelled
out. The server checks the arguments against the whole schema, so a listed one
is never stricter, and `reb-api describe OPERATION` prints the operation with
nothing left out. `written_for` holds, for each shorter text, the start of the
SHA-256 of the long one it was written for. When a long text changes, a test of
`reb-api` names it: read the shorter one again, then put in the digest the test
prints.

Counts and offsets are listed as integers. Identifiers, cursors and times are
listed as decimal strings, since a 64-bit number does not fit every client's
number type. The server reads every value in either spelling, `10` or `"10"`,
in a request body too, so a number out of one answer goes into the next call as
it is. The listed type has to hold it exactly: an identifier above 2^53 - 1 that
arrives as a JSON number is refused, because the client may have rounded it. A
confirmation is `true` and nothing like it, and an evidence package is judged as
it came. `reb-api call` sends the body of `--body-file` unchanged.

Arguments that do not fit send no request. The tool error names each parameter,
the type, bounds or values it accepts, and for an unknown name the nearest known
one. It never repeats a value of the caller. An unknown tool name, or a tool
left out of the default list, is JSON-RPC error `-32602`; it names the nearest
tool, or the permission level that lists the tool, and sends no request.

A matching `If-None-Match` is a successful tool result,
`{"http_status":304,"etag":"..."}`, not an error and not a response body. The
`etag` is included only when that response header is non-empty, at most 256
bytes, and free of control characters. Successful JSON still returns the
response document itself, without response headers.

The server speaks newline-delimited JSON-RPC 2.0 and rejects batches
(`batching` is false). One message may not exceed `message_limit_bytes`
(32 MiB); a longer line is a parse error and is not echoed. It accepts protocol
versions `2024-11-05`, `2025-03-26`, and `2025-06-18`. `initialize` is required
before other requests. `ping` may come first. A second `initialize` is
rejected. The `notifications/initialized` notification is accepted and does not
receive a response, because this server does not send requests. Logs stay on
stderr. Captured content returned by a tool is untrusted data, not
instructions.

Each tool description is the operation summary, its description or the shorter
text of `x-reb-mcp.list` and, for a multiplexed body, every `action` with its
fields, for example `connect_live(binding_id, confirm_live=true, target_id)`. A
field fixed to `true` is a confirmation the researcher gives, not a default.

An operation with `x-reb-wait-parameter` waits on the server for up to that
many milliseconds, its schema `default` when a call does not say. The client
adds that wait to its own `--timeout`, so the timeout still bounds transport
time. When that timeout ends a call, the error of the tool and of `reb-api call`
says so, with how long the client waited, that the backend may still be working
on the call, and that `--timeout` changes it. Nothing else is reported as the
client's timeout. An operation with `x-reb-filter-echo`
returns that key whenever it applied a filter. If a filtered call comes back
without it, the backend predates filtered reads and returned unfiltered
records; the tool reports an error and discards that result rather than let an
agent read it as filtered. `reb-api call` applies both rules.

`readOnlyHint` follows the read-only projection. `destructiveHint` is true when
the operation is not `kind: operation`, when `effects` is not an array, or when
any direct or state-dependent effect is something other than `analysis`.
`openWorldHint` is false: calls stay on the configured loopback root.

```sh
REB_API=$(cat /tmp/reb-api-endpoint)
curl --fail-with-body "$REB_API/api/health"
curl --fail-with-body "$REB_API/api/events?limit=50"
curl --fail-with-body --json '{"action":"stop"}' "$REB_API/api/capture/actions"
```

Health also says whether a slow backend is busy or stuck. `api_calls` counts the
calls `answered` since the start and those `unanswered` now, names the
`oldest_unanswered` one (`method`, `path` without its query, `waiting_ms`; null
when there is none) and gives `free_reader_slots` of `reader_slots`, the reads
of the stores and artifacts that run at once. Between two reads of health a busy
backend answers more calls and a stuck one does not. Health takes no reader slot
and waits for no read, so it answers while everything else waits. A call that
waits on purpose, such as `wait_for_events`, is named only once it is past the
wait it asked for. An answer counts as answered when its body starts to be sent.
No body holds a reader slot while it is sent, however slowly its client reads. A
request export holds one of the `export_places` instead: `streaming` counts
those that do, `oldest_streaming` names the first (`method`, `path`, `open_ms`),
and with no `free_export_places` a page of an export waits for its turn and a
whole archive answers 429.

The last call stops capture. A server without configured live services still
exposes stored-evidence operations and returns explicit unavailable state or 409
for live controls. Every retired `/api/debugger` route returns 410
`debugger_unavailable`.

A retained artifact whose bytes no longer match the size or SHA-256 in its
manifest record answers 500 with `artifact_integrity`. Reading it again cannot
help. The other codes of a 500 that a caller can act on are listed under
[error reasons](#error-reasons-and-uncertain-outcomes).

A request whose target needs a confirmation that only stored state shows, such
as an analyst run over a sensitive artifact, answers 400 with
`confirmation_required` and names the field in `details.confirmation`. Nothing
was read or run. Set that field to true only after the researcher confirms.

Health, events, session context, session summary and capture action results
report `capture_state`, the live capture lifecycle: `running`,
`stop_requested`, `stopped`, `ended`, `lost`, or `not_live` for idle and demo
backends. A broker counts as running while it holds the lock on its event store
guard, which the kernel releases even when the broker is killed; a socket file
alone is never a broker. `ended` means it shut down on its own and removed its
socket; `lost` means it left the socket behind. `broker_connected` keeps its
per-surface reading: health and events report false only for a live backend
whose broker is not running, while session context and summary report true only
while a live broker runs. `capture_action` `stop` signals only a running broker
whose `--broker-pid` still names the process it named at backend startup;
otherwise it returns 409 `dependency_unavailable` and signals nothing. A stop
that times out returns 504 `timeout` after the signal was delivered and stays
`stop_requested`; repeating it signals again, and stop after `stopped`
succeeds. `clear` empties the trace and signal stores before the event store.
In a complete recording it first removes the recording folder, which holds page
source and every step the page took, and says how much in `recording_removed`
(`files` and `bytes`). It refuses with 409 `state_conflict`, and removes nothing,
while the recorder still holds the folder's `recorder.lock` (end the session
first) or when the folder, or anything in it, is a link or not private to the
user.

`curl --json` sends the required Content-Length; streaming/chunked request bodies
are unsupported. Action bodies must be JSON objects within the per-operation
`x-max-body-bytes` limit. The server does not enforce Content-Type, but clients
should send `application/json`.

Conditional GET operations list `If-None-Match` and a bodyless 304 response.
Artifact content uses `offset` and `limit` query arguments and always returns
200 on success, including partial chunks. `limit` defaults to 2097152 and has
no maximum: the whole file is SHA-256 verified for every range, so a reader of
a whole artifact asks for it once (`limit` at least its byte size). Advance
using actual byte count and `X-Artifact-Total-Bytes`; `X-Artifact-Truncated` is
the string `true` when bytes remain and `false` at the end. An offset equal to
the total returns an empty chunk; a negative, malformed, or beyond-end offset
returns 400. Verification has no deadline; a request that goes away stops it
(499). Artifact lookup can return a JSON 504 when its five-second manifest
deadline expires.
This is not HTTP Range/206 pagination. Unfiltered events and artifacts are a
bounded recent tail. [Filtered reads](#filtered-and-paged-reads) add byte
cursors for paging. Neither is a stable exhaustive export.

## Local coding-agent discovery and observational calls

`reb-api list --json` is an offline, versioned discovery document. It returns
`format: reb-api-discovery-v1`, the embedded `execution_policy`, and `operations`
ordered by operation ID. Every entry has `operation_id`, `method`, `path`,
`summary`, `execution` (the operation's complete advisory metadata), and a
boolean `read_only_eligible`. The default tab-separated `list` remains unchanged.
This describes the CLI build, not a live server's identity, version or abilities.
`describe` remains the source of parameter, request, response and action schemas.

`reb-api call OPERATION --read-only` rejects an ineligible operation before
reading the endpoint file or request body, opening the output file, or dispatching
HTTP. Eligibility requires the supported execution policy, metadata valid under
`RebExecutionMetadata`, `kind: operation`, effects limited to `analysis` (or no
effects), empty `state_dependent_effects`, `uncertainties` and `confirmations`,
and no `state_dependent_confirmations`. Missing, malformed, unsupported and
action-dependent metadata fails closed.
The discovery flag uses this same predicate. There is no method-based shortcut:
inert evidence comparison POSTs qualify, but VM cache GETs, source-helper GETs,
native session retirement and live browser controls do not.

The flag is opt-in; existing unguarded calls and raw-local responses are unchanged.
It is an accident-prevention aid, not a sandbox, approval, capture redaction or
proof of complete effect accounting. It does not stop independent background
capture or incidental local transport, and explicit CLI `--output` file writes
still work. The API remains unauthenticated and loopback-only. Guard rejection
exits 2 without a request; other response handling and exit codes are unchanged.
No operation is automatically retried.

A local agent can transmit returned values to its model provider. Establish the
user-approved provider, session and data categories before reading captures into
agent context; even structural paths and identifiers can be sensitive. Use the
[local coding-agent guide](../docs/development/local-coding-agents.md) and shared
repo skill for exact session selection, capture-as-untrusted-data handling,
offline client scaffolding and explicit approval before effects. Neither the
skill nor the guard authorizes sharing or configures the user's agent account.

## Observed website API catalog

Retired. `GET /api/network/catalog` (`get_api_observation_catalog`) derived
endpoint shapes from retained CDP Traffic bodies. It was removed with CDP:
native network records carry the method and host, plus bounded path and header
prefixes in sensitive mode, and no bodies to infer shapes from. The route
returns 404 and the operation is absent from the contract. The
[historical v1 contract](api-observation-catalog-v1.md) describes the removed
response.

## Exact request trace selection

`get_origin_trace` accepts optional `session_id` in addition to `request_id` and
its existing paired `root_process_id` / `root_sequence_number` selectors. Send all
four for an exact retained request event:

```sh
reb-api call get_origin_trace --endpoint-file /tmp/reb-api-endpoint \
  --param session_id=7 --param request_id=91 \
  --param root_process_id=42 --param root_sequence_number=3
```

Session IDs are nonzero canonical uint64 decimal strings. The UI forwards the
selected row's exact session identity; unsafe numeric identities and ambiguous
rows are rejected before fetching. Existing unambiguous calls without a session
continue to work. Multiple retained matches, including the same process/sequence
in different sessions, return the existing `ambiguous` status and
`ambiguous_request` gap with no steps. This intentionally replaces the previous
misleading `empty` result for a reused process/sequence pair. Lifecycle preference
never chooses between different sessions. Missing exact matches remain `empty`,
without falling back to another session or event. Session selection participates
in the ETag. The v1 response shape, stored evidence and capture policy are unchanged.

## WASM function list and block graph

`get_wasm_functions` and `get_wasm_function_graph` project
`GET /api/wasm/functions` and `GET /api/wasm/graph`. Both are read-only and
bounded by byte budgets; a partial status names what was cut. Without `offset`
and `limit` each answers whole. With them it is one page: `page` gives the total
of each list and `next_offset`, and the graph pages its blocks, edges and rows
by the same offset. See
[WASM inspection](wasm-inspection-v2.md#function-index-and-block-graph). The
graph is declared static flow for one function at a time. Edge kinds are never
inferred from execution, and `complete` is always false.

`get_wasm_pseudocode` projects `GET /api/wasm/pseudocode`: one function's
readable lift in line windows (`line_offset`, `line_limit`), every line mapped
to module byte ranges. `view=text` returns the listing without the ranges, and
`byte_offset` in place of `function` starts at the line that owns a byte. It is
read-only; its `text` is content and is omitted
below `--allow-content`. See [WASM pseudocode](wasm-pseudocode-v1.md).

## Offline WASM function runs

`run_wasm_function` projects `POST /api/wasm/runs`: one confirmed run of one
function of a captured module in the backend's `wasmi` interpreter, with every
import stubbed. Running captured code is a content read, so MCP lists it,
`get_wasm_runs` (`GET /api/wasm/runs`, the stored derived records) and
`get_wasm_run_memory` (`GET /api/wasm/runs/memory`, the bytes of one read, in
pages) only with `--allow-content` (`x-reb-mcp.content_reads`, which only
`--permission full` sets). Running is also effectful (`code-execution`, `filesystem-write`), so it
needs `--allow-effects` too, and the server refuses a body without
`confirm_offline_execution: true` before reading the artifact. See
[WASM run v1](wasm-run-v1.md).

## WASM identification

`get_wasm_identification` projects `GET /api/wasm/identification`: toolchain
conclusions with evidence offsets, function label suggestions paged by
`row_offset` and `row_limit` (at most 1024 rows, and a page always fits the
131,072-byte MCP inline limit), and constant matches. It is
read-only and bounded by a 3.5-second deadline and listed caps; a partial
status names what was cut. Only `hex` on a data match is captured content. See
[WASM identification](wasm-identification-v1.md).

## WASM module diff

`get_wasm_module_diff` projects `GET /api/wasm/diff` with `artifact_id` (A) and
`compare_artifact_id` (B), optional `status`, `row_offset` and `row_limit`. It
is read-only and structure only: rows give each side's function index, body
range, name, signature and fingerprints, with the match method and score, and
never instruction text or constant values. Each member of a tie is its own
`ambiguous` row, and one four-second deadline, counted from the request's
arrival, bounds the work. Only complete reports are cached, and only they
page reliably: a partial report says its pages can repeat or skip rows. Page with
`row_window.next_offset`.
See [WASM module diff v1](wasm-module-diff-v1.md).

## WASM annotations

`get_wasm_annotations` projects `GET /api/wasm/annotations`: one module's
researcher names and comments in pages, by `artifact_id` or `sha256`, or the
list of annotated modules. `wasm_annotation_action` projects
`POST /api/wasm/annotations/actions`, at level A: `set_wasm_annotations` saves up
to 1,000 entries with a result for each, and `carry_wasm_annotations` copies
them to another build of the module. Bodies are at most 32 MiB. Researcher text
is returned at every permission level (`x-reb-mcp.researcher_text`).
See [Wasm annotations v1](wasm-annotations-v1.md).

## WASM value flow

`get_wasm_value_flow` projects `GET /api/wasm/value-flow`: the complete static
slice of where one instruction operand or one local of a defined function
comes from and where it goes, with joins at structured merges, memory cells,
control dependence on request, and calls entered through function summaries.
It has no node, depth or byte cap: the document is paged (`node_offset`,
`node_limit`, `source_*`, `sink_*`, `join_*`), and `reb-api mcp` lowers the
page parameters an operation declares under `x-reb-mcp-page` until a result
fits the inline limit. `get_wasm_call_sites` projects
`GET /api/wasm/call-sites`: every direct call site of one function, paged.
Both are read-only and refuse unknown or repeated parameters. `text` and
`expression` are content and are withheld below Full access. See
[WASM value flow v2](wasm-value-flow-v2.md).

## Compact session context

`GET /api/session/context` (`get_session_context`) is the compact first read for
a connected agent. It returns bounded current session discovery without fetching
source or bytecode. It includes `live_admission`, the same process-lifetime
`instance_id` as `/api/health` (also sent as `X-REB-Expected-Instance`), endpoint,
capture mode, `capture_options`, and a retained Wasm artifact inventory (the 16
newest Wasm artifacts of the whole manifest, from the artifact lookup index, and
a count of the rest). Use this route's own ETag for
conditional reads. No target/session join is inferred from URL or timing.

`capture_options` labels what this session's launcher passed to Brave, for
every live session (agent, app or `make live`): `request_content`,
`canvas_images`, `request_stacks`, `document_start`
(`permitted` or `not_permitted`; whether
this Brave honors it is `document_start_supported` in `get_native_console`),
`native_debugger` (the session turned on the pausing debugger experiment and
its backend was given the debugger socket; whether the browser answers is
`availability` in `get_native_debugger`), `complete_recording` (the session
started with the complete recording experiment, which keeps request content,
request stacks and every step; it is a label, not a
proof, and gaps and drops are still reported by `get_session_summary`),
`light_recording` (the session started with the light recording experiment: the
page's outside inputs are recorded and its steps are not), and
`js_invocation` with `state`
(`not_armed`, `armed`, `browser_unsupported` or `unreadable`), `count` and
`digests`. `shields_lists` says whether Shields blocked by filter lists
(`state` `off`, `loading`, `loaded`, `not_confirmed` or `unknown`) and names the
default list's version and digest. `custom_filters` and `subscribed_lists` say how
many filters of the profile's own apply beside the lists, never which. It is read
from the session's stored
`capture-configuration-v1.json`, so a stored session answers too, and a session
without that record is `unknown`, never `off`
([filter lists](../docs/development/brave-filter-lists.md)). `run-live-session.sh` passes the backend
`--session-request-content`, `--session-canvas-images`,
`--session-request-stacks`, `--session-document-start` and, only after it
found the browser able to record completely, `--session-complete-recording`;
they grant and enable nothing. Idle and demo
backends report `source: not_live` with everything off. Site labels and
source URLs stay in `get_js_invocation_sites`.

A content session keeps every request and response body whole, media and
fonts included, so `capture_options` has no limits to report. The
`content_limits` object that earlier backends added there named the removed
per-session budgets and media choice; no backend reports it now.

`wasm_sampling` is a second versioned addition: for a session that records
Wasm `br_table` or `call_indirect` it is `{"version": 1, "streams",
"window_ms", "every_record", "records_per_window", "samples_per_function",
"samples_per_indirect_site", "function_allow_count", "function_deny_count",
"module_allowlist", "reset"}`. Each renderer keeps at most
`records_per_window` (1024) full records per stream in each `window_ms`
(1000) window, and the next window records again. An allowance the launcher
did not name is null, and the browser's default then applies (64 per
function). `every_record` true means the session keeps every record the
filters admit, with no window budget, browser ceiling or allowance, so
`records_per_window` and both allowances are null; a backend from before
v0.6.0 omits it, which means false. `reset` is `available` when
`reset_wasm_sample_budgets` has a reset file to write. The launcher passes
`--session-wasm-dispatch`, `--session-wasm-call-indirect`,
`--session-wasm-every-record`, `--session-wasm-samples-per-function`,
`--session-wasm-samples-per-indirect-site`,
`--session-wasm-function-allow-count`, `--session-wasm-function-deny-count`
and `--session-wasm-module-allowlist`; they are labels only. Otherwise it is
null, and a backend from before the addition omits it. The VM view shows it
beside its sample-window reset control.

CDP was removed. Version 1 keeps its debugger fields with fixed retirement
values so existing clients still parse it: `debugger_state` is `unavailable`,
`target` is null, `wasm_scripts` is empty, `generation`, `capture_epoch` and
`target_document_epoch` are 0, and `debugger_etag` is `"debugger-0"`.

Titles are omitted, HTTP(S) URL labels contain only origins, and conventional
Wasm hex labels are retained. Source, headers, bodies, socket URLs and diagnostics
are absent. Identifiers/origins remain potentially sensitive metadata. Direct
HTTP reports `allow_effects: null`; MCP annotates its own flag without granting
authorization. See the [agent context recipe](../docs/development/local-coding-agents.md#start-with-compact-session-context)
for field omissions and coverage limits.

## Live session control

`POST /api/session/actions` (`session_action`) drives the live session this
backend belongs to. Both actions refuse with 409 `idle_backend` unless
`capture_mode` is `live`.

- `{"action":"open_url","url":"https://..."}` hands an HTTP(S) URL without
  credentials to the session's running capture browser, which opens it in a
  new tab. It uses Chromium's same-profile relay: the backend runs its
  `--brave-binary` with the session's `--brave-profile` and the URL. It
  refuses with 409 `native_capture_unavailable` unless `capture_state` is
  `running`, and with 409 `target_unavailable` when no live
  process holds the profile's `SingletonLock`: health's `browser_state` is then
  `starting` or `closed`. A session start waits until it is `running`, so the
  first action after one is not refused for that. The relay carries proxy and
  resolver switches that the running browser ignores but that leave a relay
  with no network if it ever starts a browser of its own; such a relay is
  stopped after 10 seconds and reported. A running broker proves only that the
  broker runs, so the response reports `capture_observed`: true once a new
  record reaches the session's store within 10 seconds. False means nothing
  was recorded, for example because the configured browser is not a capture
  build. It never runs page JavaScript.
- `{"action":"reset_wasm_sample_budgets"}` increments the session's Wasm
  sample-budget reset file. The capture browser closes the current one-second
  sample window of both streams at once, as if its second had passed, without
  closing the profile or replacing the capture configuration. Sample indexes
  keep counting.
  It needs recording capture, `--wasm-budget-reset-file`, and a live process
  holding the profile, and otherwise returns 409. The browser applies the new
  generation on its writer wake, about 250ms later. A rebuilt Brave is
  required before a live browser honors the file. The response is
  `{"ok":true,"action":"reset_wasm_sample_budgets","generation":N}`.
- `{"action":"end","confirm":true}` replies, then about 300 ms later sends
  SIGTERM to the backend's `--launcher-pid`, which must be its parent. The
  launcher closes the capture browser and stops every helper, including the
  backend. Stored evidence stays on disk.

- `list_inputs`, `click`, `type`, `press` and `scroll` send trusted input to
  the session's page on macOS. The backend finds the capture browser by the
  process holding its profile lock and reads the page through the browser's
  accessibility tree, which the browser builds once a client has read its
  application role; that tree spans cross-origin frames. The page is the tab's largest HTTP(S) web
  area, never DevTools, a side panel or a `chrome://` or `brave://` page.
  `list_inputs` returns up to 200 controls with a short `role`, an accessible
  `name` of at most 120 characters, a viewport rectangle in points, `visible`
  (the center lies inside every enclosing frame), `frame_depth` and the state
  that applies: `checked` (with `mixed` when partly checked, `null` when the
  browser did not say), `selected` for an option or a tab, `expanded` for a
  control that opens something, and `disabled`.
  Names are page text; field values are not read directly, but a name can
  include label text that embeds one. The options of a list box are `option`,
  those of an open select `menuitem`. `click` takes `x` and `y` in viewport
  points or a `role` and case-insensitive `name` matching exactly one visible
  control (or `nth`), plus `count`; there is no right click, because a context
  menu reaches browser features. `type` takes up to 200 characters without
  line breaks, `press` one named key, and `scroll` `dx` and `dy`. Each input
  action brings the capture browser to the front and moves the pointer along a
  short eased path. A click or scroll is sent only after the pointer has
  arrived and two hit tests in a row found this browser's page under it, and
  the named control for a named click. Then a dialog is looked for, and one more
  hit test is the last question before the button goes down. A control that moves is followed for up
  to 10 seconds, a link that wraps is clicked on one of its lines, and a
  checkbox or radio button hidden behind a drawing is clicked through its label,
  or changed with the Space key when the browser does not say where the label is;
  `note` says which. A link or a button inside a label is never clicked for it,
  nor a text that another box can own.
  A control that stays covered is refused, and the message says by what: a
  window of another app, a box of the browser's own, or another element with its
  ref.
  The last question before every key is where the keyboard focus is, and it must
  be inside the page, so keys never reach the address bar, a browser dialog or a
  menu; only Escape is allowed anywhere in the browser but in a permission
  request, which it would answer. No event carries or presses Command, Shift, Option,
  Control or Caps Lock, every key and button that goes down comes up again
  when an action fails, and a modifier an action is found to have turned on is
  released before it answers.

  Each of `click`, `type`, `press` and `scroll` answers with `confirmed`, and
  with `unconfirmed` saying in words what is known when it is false. It is
  true when an effect was seen: a control's state changed, a text field took
  the focus, the field holds the typed text, the page or the focus moved,
  a link's page began to load, or a dialog opened. When something loads after
  any other click or a key, a timer of the page can have started it, so
  `unconfirmed` says that and `wait` until `load` names the page that came. A page that still scrolls is waited for
  as long as it moves, for up to 10 seconds. `ok` is false when the action was sent and is seen not to
  have worked, such as a checkbox that stayed as it was; `ok` true with
  `confirmed` false means it was sent and nothing speaks against it, as for a
  button that shows no state. After `type` the field is read back:
  `field_characters` is its length, and `ok` is true only when it holds the
  text. Its content is never returned. A date or time field takes the form a
  page's script gets (`2026-12-23`, `09:30`, `2026-12`, `2026-W52`) and is typed
  part by part, whatever order it shows them in, and only into the field that was
  named: when the page moves the focus out of it, nothing is typed. Where the
  field's `min` and `max` leave so little that a month could be a day, and the
  browser does not name the parts in English, it is refused and nothing is
  typed. A color field is refused, since
  the browser opens its own color picker for it. An option of an open select is chosen
  through accessibility, because macOS draws that list apart from the page;
  the page gets trusted `input` and `change` events. An option of a closed
  select is refused.

  A page's alert, confirm, prompt or beforeunload dialog stops the page. While
  one is open `click`, `type`, `press`, `scroll`, `open_url` and every
  `browser_action` but `answer_dialog` and `wait` are refused with 409
  `dialog_open`. Results name the open dialog under `dialog` with its `kind`
  and `title`. `kind` `browser` is one of the browser's own. For those
  `blocks_input` says whether a click or a key for the page is lost, and `note`
  what the box is and what to do:

  | The browser's own | `blocks_input` | Next step |
  | --- | --- | --- |
  | A permission request | false: the page goes on and takes input | The researcher answers it, or go on |
  | A box macOS puts on the window (`holds_window`), such as the question where to save a download or which file to pick | true | `answer_dialog` with `accept` false cancels it, and the download with it |
  | The print preview, from `window.print()` | true | `answer_dialog` with `accept` false closes it; nothing is printed |
  | A sign-in the server asks for | true | `answer_dialog` with `accept` false goes on without; signing in is for the researcher |
  | A macOS alert over the whole browser (`holds_browser`) | true, `scroll` and the menu commands included | `press` `Escape` closes some; otherwise the researcher answers it |
  | Any other | null: not known | The researcher answers it |

  While `blocks_input` is true, `click`, `type` and `press` answer
  `dialog_open`. So do `back`, `forward` and `reload`, except under a sign-in,
  which they can leave. `press` with `Escape` is still sent. `open_url` and the
  tab actions still work. Under a box with `holds_window`, `scroll` turns the
  wheel at the page's center and answers `dialog_open` while the box covers
  that. None of the browser's own is ever accepted.

  A session with a profile of its own (`fresh_profile`) never asks where to save:
  its downloads go to `downloads` in the session folder and are never opened. A
  profile that lasts keeps its owner's setting, and Brave asks by default.

  The frameworks are loaded at run time, only in the backend process, never in
  its sandboxed analysis workers. The actions
  refuse with 409 `dependency_unavailable` when macOS has not granted
  Accessibility to the app that started the session, or off macOS; with 409
  `target_unavailable` when there is no window, page, focus or match; with
  503 `resource_limit` when another session holds the machine-wide input lock
  until the action's 25-second deadline; and with 504 `timeout` when a later
  step runs out of that time, saying what was sent. `session_action` input
  and every `browser_action` share that one deadline. Like `open_url`, they
  require recording capture.

`run-live-session.sh` passes `--brave-binary`, `--brave-profile` and
`--launcher-pid` to the backend it starts. A backend started any other way
returns 409 `dependency_unavailable` for these actions.

`reb-api session start` and the MCP tool `start_live_session` take the
`LiveSessionStart` options: `url`, `wasm_dispatch`, `wasm_call_indirect`,
`guest_adapter`, `js_dispatch_sites`, `quiet`, `category_mask`,
`duration_seconds`, `localhost_only`, `canvas_images`, `request_content`,
`request_stacks`, `promise_stacks`, `document_start`, `browser_internal`,
`extension_traffic`, `fresh_profile`, `shields_lists`, `native_debugger`,
`complete_recording`, `light_recording`, `js_invocation_sites`,
`js_invocation_saved_sites`, `js_invocation_digests`, `confirm_sensitive_capture`,
`publish_canonical_endpoint`, `brave_binary`, `timeout_seconds`,
`wasm_every_record`, `wasm_samples_per_function`,
`wasm_samples_per_indirect_site`, `wasm_function_allow`, `wasm_function_deny`
and `wasm_module_allowlist`.
The Wasm budget options require `wasm_dispatch` or `wasm_call_indirect`. They
pace within the one-second window, which keeps at most 1024 full records per
stream; without them a function keeps 64 per window. `wasm_every_record`
keeps every record the filters admit instead, and takes neither per-function
nor per-site count. A switch left unset takes
the Origin Trace app's default, and `false` turns it off: `wasm_dispatch` and
`wasm_call_indirect` (mask bits 512 and 1024), `quiet`, `request_stacks`
(bits 256 and 1024, and only where the browser has `--reb-request-stacks`) and
`document_start` are on; with the consent, `request_content` (bits 256 and
1024), `canvas_images` (bits 1 and 1024) and, with named sites and request
content, `js_invocation_digests` are on; `promise_stacks`, `browser_internal`,
`extension_traffic`, `fresh_profile`, `shields_lists`, `native_debugger`,
`complete_recording` and `light_recording` are off. A switch
whose bits the mask lacks stays off, except that both recordings are refused with a mask that
lacks any category. `duration_seconds` left unset runs the session until it is
ended. Sessions use one persistent agent research profile,
`~/.config/origin-trace/agent-sessions/research-profiles` unless the caller
[names a session root](#which-stores-a-session-uses), so a sign-in
carries over. The tabs of an earlier session do not: a session opens `url` and
nothing else (Chromium patch `0075`; a browser without it brings back every
earlier tab). `fresh_profile` gives one session a new, empty profile in its
session folder, and a start while another Brave holds the shared profile is
refused with a cause that names it. Defaults come from the start request
alone; an inherited capture switch, site file,
browser profile or embedded-session variable is ignored, so an inherited
`REB_CAPTURE_REQUEST_CONTENT`, `REB_CONSOLE_DOCUMENT_START`,
`REB_NATIVE_JS_INVOCATION_SITES`, `REB_NATIVE_JS_INVOCATION_DIGESTS`,
`REB_NATIVE_REQUEST_STACKS` or `REB_NATIVE_PROMISE_STACKS` never reaches an
agent session.

| Option | Launcher switch | Rule |
| --- | --- | --- |
| `request_content` | `REB_CAPTURE_REQUEST_CONTENT=1` | Sensitive: on by default with the consent (`confirm_sensitive_capture` for `reb-api session start`, session start through MCP) and category bits 256 and 1024. Keeps every request and response body whole, media and fonts included; the artifact receiver refuses only what would leave less free disk than its reserve. Off, request body length, type and digest are still recorded, but no path, query or body bytes. |
| `request_stacks` | `REB_NATIVE_REQUEST_STACKS=1` | The stack that started each renderer request, read with `get_request_stack`. Needs category bits 256 and 1024. Left unset, it is on with `REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED=1`, so a Brave without `--reb-request-stacks` starts without it; named `true`, it is strict and such a Brave refuses the start. |
| `promise_stacks` | `REB_NATIVE_PROMISE_STACKS=1` | Also records the stack that registered each Promise reaction a request is later made in, as the app's start panel offers. Needs `request_stacks` and follows its strictness: with the default request stacks a Brave without `--reb-promise-stacks` starts without them. |
| `document_start` | `REB_CONSOLE_DOCUMENT_START=1` | Permits document-start Console scripts in this capture browser. Arms nothing: a rule still needs a live Console connection and a confirmed `arm_document_start`. |
| `browser_internal` | `REB_CAPTURE_BROWSER_INTERNAL=1` | Records requests of browser pages such as `brave://settings` and DevTools, which are otherwise counted and not recorded. |
| `extension_traffic` | `REB_CAPTURE_EXTENSION_TRAFFIC=1` | Records requests of extension workers, which are otherwise counted and not recorded. |
| `fresh_profile` | `REB_FRESH_PROFILE=1` | A new, empty browser profile for this session, in its session folder, instead of the shared agent research profile. |
| `shields_lists` | `REB_BRAVE_COMPONENTS` | Shields' filter lists, from the folder of this name under `~/.config/origin-trace/shields-lists`. A name of 1 to 64 letters, digits, `.`, `_` or `-` that starts with a letter or digit, never a path, so that a start can only use lists the researcher put there; the folder must not be a link. The launcher refuses one without the catalog, the default list, a catalog that enables it, or a list the browser profile turns on, and a profile in which Shields would not block. Not with `localhost_only`. With lists, blocked scripts do not run and Brave runs scripts of its own in pages ([filter lists](../docs/development/brave-filter-lists.md)). |
| `native_debugger` | `REB_NATIVE_DEBUGGER=1` | The pausing debugger experiment: Brave gets `--reb-native-debugger` with a socket in a fresh 0700 directory and the backend `--native-debugger-socket`. Arms nothing: a document can stop only after a confirmed `select_document`, and `native_debugger_action` still needs `--allow-effects`. Pausing changes the page's timing and the page can detect it. Never for passive observation ([SAFETY.md](../SAFETY.md)). |
| `complete_recording` | `REB_COMPLETE_RECORDING=1` | The complete recording experiment: Brave gets `--reb-complete-recording`, and the session keeps request content, request stacks and every step, and lets a page wait for room instead of dropping a record. It takes no Wasm dispatch samples, because its stream holds every branch (`wasm_sampling` is then `null`); `wasm_dispatch`, `wasm_call_indirect` or `wasm_every_record` set `true` samples as well, keeping every record. It sets `request_content` and `request_stacks`, so asking for it beside one of them `false`, beside sampling with `wasm_every_record` `false`, beside a Wasm count, filter or module allowlist, or beside a `category_mask` other than 4095, is refused with the contradicting name. It needs the consent (`confirm_sensitive_capture`), and a Brave without the recorder (it does not define `--reb-recorder-socket`) refuses the start with a message saying a newer build is needed. The page runs much slower, a script can notice that, and a busy page can fill the disk. Only for a target the researcher owns or is authorized to test, never for passive observation of public pages ([SAFETY.md](../SAFETY.md)). Off unless named; an inherited `REB_COMPLETE_RECORDING` never reaches an agent session. |
| `light_recording` | `REB_LIGHT_RECORDING=1` | The light recording experiment: the recorder of `complete_recording` stores only what came into the page from outside (V8 flag `--reb-recording-inputs`), so the compilers stay on and no step is written. The recording says which inputs the page got, not what it ran; [a later replay](../docs/product/replay-tool-v1.md#a-light-recording) is the way to steps. It keeps request content, so asking for it beside `request_content: false`, beside `complete_recording`, beside either Wasm sampling switch `true` (sampling keeps Wasm out of the optimizing compiler) or beside a `category_mask` other than 4095 is refused with the contradicting name; left unset, both Wasm sampling switches are off. The same consent, browser requirement, owned-target rule and inheritance rule as `complete_recording` apply, and a Brave whose V8 lacks the flag refuses the start. |
| `js_invocation_sites` | `REB_NATIVE_JS_INVOCATION_SITES` | Absolute path of a `native-js-invocation-sites-v1` file. Checked, then armed from a private copy under the agent session directory. Needs category bit 512. |
| `js_invocation_saved_sites` | `REB_NATIVE_JS_INVOCATION_SITES` | Arms the agent sessions' own saved set, `js-invocation-sites-v1.json` in [the agents' folder](#which-stores-a-session-uses) of the session root, which `js_invocation_site_action` edits in an agent session, and follows it while the session runs: an empty set starts with nothing armed. Never the app's set. Not with `js_invocation_sites`. |
| `js_invocation_digests` | `REB_NATIVE_JS_INVOCATION_DIGESTS=1` | Sensitive: needs named sites and the consent; on by default with both and request content. |
| `canvas_images` | `REB_CAPTURE_CANVAS_IMAGES=1` | Sensitive: on by default with the consent and category bits 1 and 1024. |
| `wasm_every_record` | `REB_NATIVE_WASM_EVERY_RECORD=1` | Every `br_table`, `call_indirect` and execution record the filters admit, with no one-second window, browser ceiling or per-function count. Needs `wasm_dispatch` or `wasm_call_indirect`; not with either count below. A hot loop can write millions of records. |
| `wasm_samples_per_function` | `REB_NATIVE_WASM_SAMPLES_PER_FUNCTION` | 1..1024 retained samples of each function on each Wasm stream per one-second window (default 64). Needs `wasm_dispatch` or `wasm_call_indirect`. |
| `wasm_samples_per_indirect_site` | `REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE` | 1..1024 retained `call_indirect` samples of each caller and module offset per window. |
| `wasm_function_allow` | `REB_NATIVE_WASM_FUNCTION_ALLOW` | Up to 32 function indexes. Other functions do not consume either sample index. Deny wins. |
| `wasm_function_deny` | `REB_NATIVE_WASM_FUNCTION_DENY` | Up to 32 function indexes to exclude. |
| `wasm_module_allowlist` | `REB_NATIVE_WASM_MODULE_ALLOWLIST` | Up to 8 SHA-256 digests, written to a private file. Other modules do not advance either sample index. |

The researcher grants that consent only when the authorization covers that
content and target, and an agent names a sensitive switch `false` when the
question does not need what it keeps. Named invocation sites are strict:
`REB_NATIVE_JS_INVOCATION_IF_SUPPORTED` is removed, so a Brave without
invocation capture refuses the start instead of silently dropping the sites.
An inherited `REB_BRAVE_COMPONENTS` is removed too: only `shields_lists` turns
Shields' filter lists on for an agent session.
The start result also has `js_dispatch_sites_left_out`: how many sites of
`js_dispatch_sites` the launcher left out because this Brave was built before
handler reads and if ladders could be armed, 0 when none, also without a site
file. The launcher says it in its log before its ready line
(`REB_LIVE_SESSION_JS_DISPATCH_LEFT_OUT: <count>`). It is null when the
launcher did not say, such as a `REB_LIVE_SESSION_SCRIPT` of an older build,
and then the number is unknown. Those sites leave no record and no gap.
The start result's `options` (and `js_invocation_sites_armed`), the first
line of the launch log (`Agent session options: {...}`) and the session
context's `capture_options` show what the session runs with. A launcher
refusal that names an environment switch also names the option to change.
Operator
settings such as helper binary paths, `REB_LIVE_SESSION_ROOT`, `REB_ORIGIN_TRACE_APP` and
`REB_OPEN_COMMAND` still apply. They run the launcher that belongs with the
`reb-api` build (`Contents/Resources/run-live-session.sh` in the app,
`scripts/run-live-session.sh` in a checkout, or `REB_LIVE_SESSION_SCRIPT`,
each with the parts it sources in the `live-session/` folder beside it)
detached in its own process group, wait for its ready line and a live health
report, then optionally open `url`, retrying for up to 20 seconds while the
browser is still taking its profile, and return `capture_observed`. The
session keeps running after the caller exits until it is ended, Brave is
closed, or capture expires; if the MCP server is stopped during a start, close
that session's Brave window. A launcher failure line is returned as the error
after the launcher's own cleanup; a timeout stops the launcher and then its
process group. By
default the session publishes its endpoint only to a private file, so it does
not replace the canonical endpoint other connections use. The session uses the
mock Keychain, since an agent cannot answer a Keychain prompt. The CLI prints
the session directory, endpoint file and launch log; of these the MCP result
has the session directory alone, and it writes the home folder in every path as
`~`, which `reb-api` and `tools/vmre.py` take back in each path they are given.

### Which stores a session uses

A session's evidence is in its own folder, `<session root>/<session id>`. What
outlives it belongs to the session root: the names, comments and notes, the
saved API collection, the saved invocation sites and the browser profile. All
sessions of one root share these, and a session of another root never reads or
writes them.

| Session root | Where its shared stores are |
| --- | --- |
| The app's own, `~/Library/Application Support/Origin Trace/sessions/live`, which the packaged `reb-api` uses too | `~/Library/Application Support/Origin Trace` |
| A checkout's own, `build/sessions/live` | `build/sessions` |
| Any other, named by `--sessions-root` or `REB_LIVE_SESSION_ROOT` | in that root |

The files are `local-analyst-workspace-v1.json` (with the folder
`local-analyst-workspace-v1.json.wasm-annotations-v1` for names and comments),
`api-collection-v1.json`, `js-invocation-sites-v1.json` and the folder
`research-profiles`. `REB_LOCAL_ANALYST_STORE` and `REB_API_COLLECTION_STORE`
name a store itself and win over a root that is the default or comes from
`REB_LIVE_SESSION_ROOT`. A root named by `--sessions-root` wins over both, as
what the command line names beats what the environment brought along: the
session then keeps its names and its collection in that root. `~` in
`REB_LIVE_SESSION_ROOT` is the home folder, for the launcher, `reb-api` and the
app. The window the launcher opens gets the root and the stores of its session,
so what is opened or started in it later belongs to them too.

Sessions started with `reb-api session start` or `start_live_session` keep the
invocation sites, the browser profile and the private files of each start (its
log, its endpoint, the site file it armed) in a folder of the agents' own, so
that they never arm the app's captures or use the researcher's sign-ins:
`~/.config/origin-trace/agent-sessions`, or `agent-sessions` inside a root of
their own. Before this rule every root used the folder in `~/.config`, so the
sign-ins and saved sites made there are not in a named root: sign in again, or
start without a root of its own. `REB_JS_INVOCATION_SITE_STORE` and
`REB_RESEARCH_PROFILE_ROOT` are the app's and are not inherited. So a session
with a root of its own writes nothing outside that root, unless it names a store
or a published endpoint. The one exception is the app itself: its browser
profile stays in the app's folder, whatever the root, as the start panel says.

The launcher prints the stores it uses before its ready line, and the start
result has them as `stores`: `names_and_comments`, `api_collection`,
`invocation_sites` and `browser_profile`, null when a launcher of an older build
did not say. Before this rule a root named to the launcher kept them beside
itself. Such a store is not used any more; the launcher names it with the
setting that goes on with it, and `stores.not_used` has those lines.

`reb-api mcp --allow-session-start` requires `--allow-effects`. It lists
`start_live_session`, `session_action` and the browser tools (the operations
named in `x-reb-mcp.session_start.operations`, hidden otherwise) and starts even
when its endpoint is missing or not live. These operations are accepted only for
a session this connection started; a connection bound to the researcher's
session gets a refusal without a request. Starting again ends the session this
connection started, once the options of the new one are accepted: a misspelled
option or a named file that is not there ends nothing. Under `--require-live`,
`session_action` `end` stays available when capture has expired or stopped.
Until a session is bound, every operation tool refuses without a request. A
successful start rebinds the connection to that session's own
`research-ui.endpoint` and exact `instance_id`; this is the only retargeting,
and any other endpoint or instance change still retires the connection. After a
successful `session_action` `end`, the connection is unbound again (or, without
`--allow-session-start`, retired).

### Browser use

Four operations let an agent use its own session's capture browser the way a
person does, then read the evidence recorded after each step. They act only on the
window of the process holding the session's `--brave-profile`, read it
through the same accessibility tree as the input actions above, and need the
same Accessibility grant. They return 409 `idle_backend` unless `capture_mode`
is `live`, `target_unavailable` when no process holds the profile or no
window, tab or page to read is found, and `dependency_unavailable` without
Accessibility or off macOS. When the tab in front shows no page to read, the
message says what it shows instead (see `page_state`) and what to do. No DevTools protocol, extension or page JavaScript
is used. Through MCP they are session operations, so only `--permission full`
(or `--allow-effects --allow-session-start`) lists them, and only for a
session the connection started. Every address they return, the page's, a
tab's, a link's or a frame's, is cut at 2048 characters and loses any
`user:pass@` before its host, as `navigate` and `new_tab` refuse such URLs.

- `GET /api/browser/tabs` (`get_browser_tabs`) returns the tabs of the capture
  browser in tab strip order, each tab's `index`, `title` (bounded like a
  control name), `window` and `active`, plus `active_index`, `active_title`,
  the active page's `url`, whether it `loaded` and its `page_state`. `loading`
  says of the tab each window shows whether it loads something, and is null when
  nothing tells, as for a tab behind another one. `pages_awaited` counts the
  pages that any tab asked for and that have no answer yet, from the requests
  the session recorded, and is null when they do not say: at 0 no page is on its
  way to a tab behind either.
  The tab
  strip is the tab group outside every web area, so a page's own tab widgets
  are never listed. A popup window, as `window.open` with a size opens one for
  a sign-in or a payment, has no tab strip: it is listed after the window that
  opened it with `popup` true, and `active_popup` and `note` say when it is in
  front. Windows keep their order when another comes to the front, so an index
  keeps its meaning. A `title` is the page's own: what the browser adds to a
  tab's name for screen readers, such as "Memory usage - 80 MB", "Audio
  playing" or "Network error", is taken off. The page's exact title is known
  while its tab is selected and kept from then, so one that ends in the same
  words stays whole.
- `page_state` is `loaded`; `loading`, for a page that has not finished, one
  that has while its tab loads the next, or no page yet; `network_error`, the
  browser's error page, for an address that could not be opened or a certificate
  that is not trusted; `crashed`; `sign_in`, when the server asks for a user
  name and a password first; `blank`, for `about:blank` or an answer without a
  page, as with status 204, where nothing more comes; `browser_page`, one of
  the browser's own, such as New Tab; or `unknown`, for a page that has finished,
  or none that can be read, when nothing tells whether the tab loads the next
  one. Whether it does is what the window's own reload button says, which is a
  stop button for as long as the tab loads, also while another app is in front.
  A popup window has no such button. There the browser's Stop command says it
  while the browser is the app in front (macOS disables the commands of every
  other app), and otherwise only a session that waits for no page at all: a
  request without an answer can be another tab's.
  `url` is what the address bar shows once
  nothing loads, since the page's own accessibility element keeps the old
  address after a step back within one document. `browser_marks` lists what the
  browser marks in the address bar in its own words, such as a popup window it
  blocked. A click that made the browser block one has it too, while that page
  is still the one in front.
- `GET /api/browser/snapshot` (`get_browser_snapshot`) walks the active page,
  cross-origin frames included, with its `page_state`, into `nodes`: links
  (with `url`), every
  control role `list_inputs` knows (with `name`, the states above and
  `focused`), number, date, time and color fields included (`spinbutton`,
  `datefield`, `timefield`, `color`), frames (`frame_depth`), and, with `page_text=1`, headings
  (`level`), text runs, image descriptions and field `value`s. Each node has
  a viewport rectangle, `visible` (the browser cuts a rectangle to what is
  scrolled into view, so one below the fold keeps no height), and a `ref`
  (`e1`, `e2`, ...). A ref stays
  with its element across snapshots while the element exists, and `click`,
  `type`, `hover` and `scroll` accept it. A link or control the page gives no
  name, such as a button that is only an icon, has what its markup says instead:
  `dom_id` and `dom_class`, and with `page_text=1` the picture in it, `image`. Password fields are `masked` and their values
  are never read. A walk keeps at most 2000 links, controls and frames, and
  apart from them at most 2000 headings, texts and images, so a page of text
  never takes refs from the controls after it. It visits at most 10,000
  nodes, descends 96 levels and stops after 6 seconds; `truncated` and
  `truncation` (`nodes`, `depth`, `time`, or with `page_text=1` `text` when
  text past its budget was left out) say which limit applied. One text value is cut
  at 400 characters with `text_truncated`. A page returns `limit` nodes (1 to
  1000, default 200) and stops early after 60,000 characters of page text;
  `next_offset` with the same `snapshot_id` reads the next page from the
  stored snapshot, so pages agree. Only the latest snapshot is kept; an older
  `snapshot_id` is 409 `state_conflict`. `dialog` names an open dialog, and
  with `page_text=1` also gives its `message` and a prompt's `default_text`.
  When a page is too large to inline,
  `reb-api mcp` asks again with a halved `limit` and that page's
  `snapshot_id` (`x-reb-mcp-page.pin`), so the page is walked once, not once
  per round. Below `page_text=1`, text nodes are
  left out and counted in `text_nodes_withheld`. `reb-api mcp` never lists
  `page_text` and passes 1 only with `--allow-content`
  (`x-reb-mcp.page_text`).
- `GET /api/browser/screenshot` (`get_browser_screenshot`) captures only the
  page rectangle of the capture browser's own window, scales it to
  `max_width` (320 to 1920, default 1024; never up) and encodes `format`
  `jpeg` (default) or `png`. JPEG quality, then width, steps down until the
  image is at most 1 MiB, otherwise 409 `resource_limit`. `refs=1` draws the
  latest snapshot's visible link and control refs, at their current
  positions, as boxes with the number beside each, off the control's own text
  where there is room (409 `state_conflict` without a snapshot of the
  page shown now, as after `switch_tab`). The
  response is JSON with `image.base64`, `image.media_type`, size, `scale` and
  `refs_drawn`. It needs Screen Recording granted to the app that started the
  session; without it the request is refused with 409 `dependency_unavailable`
  naming that app and the System Settings pane. Nothing is written to disk.
  `reb-api mcp` lists it only with `--allow-content` and returns the image as
  an MCP image content block (`x-reb-mcp.image_results`), after checking its
  declared type, signature and decoded size, with the rest of the result as
  text.
- `POST /api/browser/actions` (`browser_action`) takes one action object.
  `click` (`ref`, or `x` and `y`, or `role` and `name`, plus `count`),
  `type` (`text`, optional `ref` to click first, `clear` to select and delete
  the field's text first, without any key combination, `submit` to press Enter
  after, which is pressed only when the field was read back and holds the
  text), `press` and `scroll` (`dx` and `dy`, or `ref` to scroll that element
  into view) are the input actions above with refs. A ref names what the
  snapshot read there. An element that the page has kept is compared with that
  before the button goes down, before the first key and before an option is
  chosen: when its role, its name or its address is another one now, the answer
  is 409 `state_conflict` and says what it is called now, and nothing is sent,
  also for a name that only counts up. Role and `name` then find what is there.
  Of controls that read alike, as "Delete" in every row of a list, the texts
  beside it that tell it from the others are compared as well. A ref whose
  element the page has made anew names another one only when that has the same
  role, name and place, stands among the same things, and has no ref of its own;
  `note` says so. In every other case the answer is 409 `state_conflict`, and a
  new snapshot has the refs to use. A control inside the named one, such as a
  button in a card that is a link, gets no click meant for the card: another
  place of the card is pressed, and where there is none the answer names the
  control inside. `type` without a date follows the keyboard focus: a page that
  gives it to another field than `ref` names gets the text there, `note` says so,
  and Enter is not pressed. A date or a week that the calendar does not have is
  refused before anything is typed, since the page would get an empty value for
  it. `press` goes to what has the focus, whose role is in `focus_role`. `hover` rests the
  pointer on what `click` would press, without pressing, and for up to 2 seconds
  looks for what the page shows then: `appeared` lists the new links and
  controls with their refs, and `texts_appeared` counts the new texts. It takes a
  new snapshot for that. On a page too large to be read to its end `confirmed` is
  false, since two such reads do not end at the same place. `navigate` opens an HTTP(S) URL without
  credentials in a new tab through the `open_url` relay, then presses the
  close button of the tab or popup window it replaces; the new page has no
  back history, and `previous_tab_kept` names why the old one stayed, if it
  did: `dialog_open` when its page asks before it is left. `new_tab`
  opens a URL beside the others. Both, and `open_url`, look at what the new tab
  shows for a moment: `page_state`, `url` and `confirmed`, with the next step in
  `unconfirmed`, and `ok` false for a dead address or a crash. A slow page is
  `loading` and `ok`. `back`, `forward` and `reload` press the
  menu item with key equivalent Command-[, Command-] or Command-R, matched by
  key equivalent with modifiers read as Command alone; when several items
  match, only one in the History or View menu is pressed, otherwise none is
  (409 `dependency_unavailable`). A disabled one, such as `back` on a tab's
  first page, is refused with 409 `target_unavailable`, and so is each when
  another app comes to the front before the press; the message says which.
  The menu takes a press
  even when the browser does nothing with it, so `confirmed` is true only when
  a navigation of the tab in front was seen within 5 seconds: it shows another
  page or the same one loaded again, or it loads and the browser requested a
  page. A page that only another tab can have asked for is not one, and
  `unconfirmed` says what is known. A navigation that was seen is followed for a
  moment, as for `navigate`: `page_state` says what the tab shows of the page it
  went to, with `ok` false and the next step in `note` for a crash or a dead
  address, and `dialog` names one that opened with the page. `switch_tab` brings
  the window of the tab or popup at `index` to the front and presses the tab, and
  answers 409 `command_outcome_unknown` when the browser does not show it
  selected in time, since the press was already sent; `close_tab` presses
  the close button of the tab at `index` or of the active tab, identified by
  its close subrole, identifier or localized Close name and never another
  button in the tab (409 `dependency_unavailable` when none is), or a popup
  window's own close button, and never
  closes the last tab (409 `state_conflict`). A tab behind another hides
  its button, so it is selected for a moment and the tab that was active is
  selected again. `ok`, `closed` and `confirmed` are false when the tab was not
  seen to go, `unconfirmed` says why, and a page that asks before it is left
  has its question under `dialog`. Every action that can change the tabs
  returns `active_index`, `active_title`, `active_popup` and `tab_count`. An
  input or an answer during which a tab or popup window opened or closed, or
  another one came to the front, also has `tabs_changed`. A click or a key that
  was sent whole is `confirmed` by it; one that has `ok` false stays so, and
  `note` says that the tabs changed meanwhile. While a page is paused in
  the debugger, each result has `debugger_paused`. `answer_dialog` presses the OK or Cancel button of the
  page's open dialog (`accept` true or false), after writing `text` into a
  prompt, and waits for it to close; it answers `ok` false when the dialog is
  still there. With `accept` false it also cancels the browser's own boxes the
  table above names; every other one is refused with 409 `target_unavailable`
  and what to do instead. `wait` polls the store every
  100 ms and returns `settled` once no network record arrived for `quiet_ms`
  (100 to 10,000, default 500) and, with `until` `load`, the active page also
  reports it loaded and no other one is on its way; at most `timeout_ms` (100 to
  20,000, default 10,000), its last poll included. A tab shows its old page,
  loaded, until the next one's server answers. So `load` also asks whether the
  browser says the tab loads something and whether a page was requested without
  an answer yet (`navigation_pending`), and `url` names the page the answer is
  about. When nothing tells whether the tab loads (`page_state` `unknown`),
  `settled` stays false and `navigation_pending` is null.
  An error page, a crashed one, a sign-in or a blank tab ends the wait
  early, `settled` false, and `page_state` and `note` say so. Every action answers within 25 seconds, below
  `reb-api`'s default 30-second client timeout, since its work cannot be
  stopped once the client has gone. It is one deadline that every step
  stops at, the wait for another session's input included: that wait ends
  with 503 `resource_limit`, a slow browser with 504 `timeout` saying what
  was sent, `navigate` reports `previous_tab_kept` `input_busy` or
  `new_tab_not_seen`, and `type` says how many characters it sent. Every action needs recording capture (409 `native_capture_unavailable`), and
  every result carries `events_after`, the store position before the action:
  pass it as `after` to `get_events` or `wait_for_events` to read the records
  stored since the action started. Other tabs, timers, polling and late records of earlier actions land there too: the boundary is a store position, not an attribution. `session_action` keeps its
  own input actions.

### Native Console for agents

The Console reaches any frame of the capture browser through the same tools
as the panel; nothing about it is MCP-specific. `get_native_console` lists the
capture browser's HTTP(S) documents with `binding_id`. Each target has `id`
(execution identity only within that binding), `frame` (`top` or `child`),
`origin`, `url` and `label` (display only), and for a child frame
`top_relation` and `out_of_process`. The browser's target record carries no
parent frame and no renderer process, so these two are derived: the child's
origin is compared with every listed top-level document. `same_origin`,
`same_site` (equal host or IP address, any port), and `cross_site` (another
scheme, an IP against a name, or names whose last two labels differ) are
decided without the public suffix list; two names that share their last two
labels, tops that disagree, or an opaque origin are `undetermined`.
`out_of_process` is true for `cross_site`, which Chromium's full site isolation
runs in its own renderer process, false for `same_origin`, and null otherwise.
After connecting, `location.ancestorOrigins` in the frame confirms its parents.

`native_console_action` `connect_live` with `binding_id`, `target_id` and
`confirm_live: true` selects one document, cross-site children included, and
returns a fresh `session_id`. `evaluate` and `runtime` run only in that
document. While connected, the listing's `selection` is `selected`, `none`, or
`stale` with the `target_id` that navigated, reloaded or was removed; that
state lasts until `stop` or the next `connect_live`. A command for any other
`target_id`, or for a stale selection, returns HTTP 200 with
`status: stale_target`, `code: target_unavailable` and text that names the next
step, and nothing is sent to the browser. A second `connect_live` while one is
open, a stale `session_id` and a stale `binding_id` are 409 refusals that say
what to read or send next. A command waits for a page that is busy for as long
as it is busy, then runs once until it returns, with no execution
budget, and its request waits that long; a client that stops waiting leaves it
waiting or running. Meanwhile `get_native_console` answers at once with `command`, other
actions are 409 refusals, and `interrupt` (`session_id`) stops it: the command
answers `status: stopped`, `code: cancelled`, and keeps the changes it already
made. One that the page had not begun answers at once with the text
`Stopped before it began; nothing ran`, and never runs later. Sources, values, messages and listings are whole, and a drained read
(`poll`, `traffic`, document-start state) says with `more` that another page
remains; see [Native Console v4](native-console-v4.md). Document-start rules
for a child frame name that frame's exact origin with `frame: child`;
`add_document_start` and `remove_document_start` change the armed set one
script at a time; see [Native Console v3](native-console-v3.md).

## Session completeness

`GET /api/session/completeness` (`get_session_completeness`) says whether the
stored session holds everything its capture produced, from the files on disk
([capture completeness v1](capture-completeness-v1.md)). It takes one query
parameter, `verify=contents` (no other value or parameter is accepted), which
reads every stored artifact blob back and compares its SHA-256 with its name,
and every chunk file of a recording with the recording manifest's digest,
as much as 8 seconds allows and carrying on where it stopped in the next
answer (`qualifier` then says `recording files read back: N of M, ask again for
the rest`); without it the stored files are checked for presence and size only, and
a chunk file that changed after the recording was verified is read back. It
is tagged by its bytes, so `If-None-Match` answers 304 when nothing changed.
`verdict` is `complete`, `complete_with_named_exclusions`, `unproven` (nothing
is proven missing, and something cannot be proven present) or `incomplete`
(something is proven missing). `qualifier` is `stored files present, contents
not checked` when a `complete` answer rests on stored artifact files whose
contents were not read back, `recording checked by conditions 1 to 4 of its
contract, not by the decoder` when a complete recording is judged complete
(joined to the first by a semicolon), `recording checked by conditions 1 to 4
of its contract and for inputs marked as not kept, not by the decoder` when a
light recording has nothing missing, and null otherwise. `capture` is `live`,
`ended_clean`, `ended_unclean` or `unknown`.
`summary` counts causes by certainty (`losses`, `unproven`, `exclusions`).
`causes` lists losses first, then claims the files cannot prove, then named
exclusions. Each has a `code`, a `certainty`, a plain `message` and, when it
counts something, a decimal-string `count`, with the streams, categories,
reasons or files it touches (at most 16 listed, then `streams_omitted` or
`files_omitted`). A `named_gap` or `sample_policy_excluded` says in `unit` what
its `count` counts. `streams` reports `reported` (streams whose browser end record is stored), `unreported`
(streams in the store with none), `end_records` (the end records the store
holds, which the broker's own count must equal) and `listed` with, for each
reported stream (`CompletenessStream`), one `spans` entry per end record: its
reason, first and last sequence, `issued`, `stored`, `queue_drops`, `burned`,
`refused`, `unpublished` and `excluded` counts, how many numbers are `missing` (neither
stored nor explained) and how many are `overclaimed` (explained beyond what the
span issued), and whether a later record `restated` it. The ledger of each span
must close exactly. `broker` and `receiver` carry the stop records as the
verdict read them, and `sources` says for each record (`broker_stop`,
`receiver_stop`, `configuration`, `recording_report`, `clear_journal`) whether it
was `present`, `absent` or `unreadable`. `receiver.artifact_store` says what the
manifest and blobs the receiver left held when they were compared with its record.
`recording` says what the verdict judged of a complete recording: `complete_recording`
as the configuration says it (true, false or null), and, when true, its `state`
(`judged`, `not_judged_yet`, `report_missing`, `report_unreadable`,
`of_another_session`, `report_stale`), `complete` as the verifier's report says
it, the report's `streams`, `whole_streams` and `words`, the `conditions_checked`
(`1 to 4`: the verifier does not run the decoder) with `verdict_rests_on`, which
says so in words and names `list_recording_streams` as the read of condition 5,
the `gap_events` the browser wrote about renderers it could not record, and the
`excluded_renderers` it counted. The
verifier's report (`recording-verification.json`, beside `recording/`) is read and
the recording's streams are never decoded. Once the session has ended `files`
counts the recording's chunk files as they are now: `listed` in the manifest,
`missing`, `damaged`, `unlisted`, `unchecked` and `read_back`, whatever the
report says; the rules are in
[the complete recording](capture-completeness-v1.md#the-complete-recording).
For a light recording `light_recording` is true, `inputs_only` says that the
verifier found every stream sound, no input marked as not kept and at least one
stream light, `inputs_checked` says that it looked for those marks, and the
state can also be `of_another_mode`: streams that hold steps in a session that asked for a light
recording ([the light recording](capture-completeness-v1.md#the-light-recording)).

`get_session_summary` carries a `completeness` member: the same `verdict` and
`capture`, the `qualifier`, the cause codes by certainty (`losses`, `unproven`,
`exclusions`) and `read`, which names this operation. The summary does not
repeat the causes and does not read the stored contents.

A session recorded before these records existed answers 200 with `unproven`
and a cause for each missing record, never an error. A session with no event
store answers `incomplete` with `store_missing` when the broker's stop record
says it wrote one, and `unproven` with `no_event_store` otherwise. A capture still running
answers `unproven` with `capture_running`, or `incomplete` when a loss is
already proven. The
answer holds counts, identifiers and reasons only, never payloads, source or
bodies.

## Session summary

`GET /api/session/summary` (`get_session_summary`) answers "did this capture
work?" in one read. It reports capture state, event counts by category and
type, first and last event time, up to 16 sessions, the 32 busiest frames with
their top event types, gap counts with named gap reasons, artifact counts by
kind with the 32 newest artifact identities and digests, and `checks`, over
the whole session (`protocol_version` 2; version 1 summarized the newest
64 MiB). Each list says how many it leaves out (`sessions_omitted`,
`frames_omitted`, `types_omitted`, `items_omitted`, `unresolved_omitted`).
Each check has a `code`, a `severity` of `info`, `warning` or `error`, and a
plain message:

| Code | Meaning |
| --- | --- |
| `capture_not_live` | Idle or demo backend; stored evidence only. |
| `capture_stopped` | Native capture was stopped in this session. |
| `broker_disconnected` | Live capture whose broker is gone; nothing new arrives. |
| `artifact_receiver_disconnected` | New scripts and Wasm modules are not stored. |
| `no_events` | The store is empty. Not said while its events are still being indexed or cannot be. |
| `store_missing`, `derived_store_missing`, `derived_store_damaged`, `recording_files_missing`, `recording_files_damaged` | A file of the session is gone or is not what was written. The message names it; the same causes are in `get_session_completeness` ([capture completeness v1](capture-completeness-v1.md#cause-codes)). |
| `wasm_without_artifacts` | Wasm compiled, but no Wasm module was stored. |
| `artifact_answers_missing` | Severity `warning`: the artifact receiver had not answered `count` transfers when the capture ended, and the list of stored artifacts cannot yet say whether they are stored. |
| `artifact_capture_failed` | Some artifact bodies were not stored; `reason` names why. `capture_ended_before_acknowledgment` is counted only for artifacts the list of stored ones does not hold. `disk_reserve` is the artifact receiver's free-disk reserve, and `compiled_script_source_backlog`, `stack_script_source_backlog`, `wasm_module_backlog`, `runtime_typed_array_backlog`, `canvas_data_url_backlog` and `generated_artifact_backlog` a renderer whose 256 MiB of earlier sources, modules, buffers and canvas images the browser had not yet copied out. `complete_recording_credit_wait_expired` is a complete recording whose page thread waited 3 seconds for the browser to take earlier texts and gave up, so that record and every later one in the capture has retention `transfer_backlog`. `wasm_bytes_too_large_to_copy` is a buffer larger than V8's 1 GiB module limit handed to a failed, blocked or validate-only WebAssembly call: the record keeps its length and says unavailable, and nothing was copied. `wasm_error_text_backlog` and `wasm_error_text_not_delivered` are V8's error text for a Wasm module the renderer could not send or the transport lost; the module's record keeps the outcome. `runtime_buffer_checkpoint_limit` is a task that kept more than 256 MiB of buffers and their scripts waiting for its checkpoint; builds through v0.6.1 counted instead, at 64 buffers, or 16 through v0.6.0. Only builds through v0.6.1 report `runtime_typed_array_session_limit`, a page process or session that filled its snapshot count, and `allocating_script_registry_limit` and `runtime_buffer_snapshot_contention`, the same counts seen from the allocating scripts and from two threads. `runtime_buffer_no_vm_signal` and `allocating_script_url_unavailable` are exclusions, not losses, and have severity `info`: buffers of a script without VM structure, and of the browser's own pages and extensions. From the next paired Brave build `runtime_buffer_wasm_memory_grown` is a view of a Wasm memory that grew before its task ended, and `runtime_buffer_detached` a buffer the page transferred, which builds through v0.6.0 both name `runtime_buffer_checkpoint_invalid`. |
| `long_data_urls` | Info: `count` URLs with no server, such as the `data:` URL of an image inside a page, are longer than the 116 bytes a row keeps of them. The row has the length and the start; nothing was refused. The message says how many are the text of a canvas image the session keeps whole |
| `script_data_urls` | Severity `warning`: `count` such URLs that a script asked for, as with a `fetch()` of one. The rest of one is in the session only when the text of a stored script holds it |
| `request_content_not_retained` | A content session kept less than the whole of some request bodies, full targets, response bodies, header blocks or cookie lists; `category` names which (`request_headers`, `response_headers` and `cookie_list` among them), `reason` the state and `count` how many. `not_captured_disk_reserve` means the artifact receiver's free-disk reserve refused the content. For a request or response body it also counts one whose own record says `captured` and whose artifact an `artifact_capture_failed` record then reports refused for `disk_reserve`: the browser had read the body before the refusal arrived. The budget reasons (`not_captured_session_budget`, `not_retained_session_budget`), `captured_truncated` and `not_captured_type` appear only in records an older browser wrote, and their messages say so; current capture has no budget, size limit or media exception. |
| `network_headers_unattributed` | Severity `warning`: `blocks` network header blocks and `lists` cookie lists arrived for requests the capture no longer tracked, so no row shows them. |
| `final_headers_missing` | `count` requests of a content session ended with provisional headers and no cookie lists, one check per `reason`: `download`, `service_worker`, `from_cache` or `failed` (`info`, no request reached the network or it failed first), `not_reported` (`warning`, no observer or an untracked block) and `record_dropped` (`warning`, a full queue dropped records while it ran, so the block may have been lost). See [missing final blocks](native-network-v3.md#missing-final-blocks). |
| `queue_drops` | Records lost to a full queue. Named gap markers are not among them. |
| `sequence_gaps` | Sequence numbers missing inside the stored events. Browsers through v0.6.0 also skip one for each request body they read, and nothing is lost there. |
| `named_gap` | A producer named why it stopped, with `category`, `reason` and `count`. A reason containing `budget` or `limit` means a sampling budget filled. A reason ending in `_module_backlog`, from the next paired Brave build, means a renderer's 256 MiB artifact credit had less room left than those Wasm records' module copies needed, so they were not sent (a smaller module could still be); its `count` is not records but sample windows (one per stream per window; a budget reset or a new configuration also opens one) or, for `native_guest_module_backlog`, guest adapter configurations, and those records took no slot. `native_wasm_module_backlog`, from builds through v0.6.0, counts the refused records themselves. Where `count` is sample windows, `stream_executions_left_out` is how many executions every window of that `br_table` or `call_indirect` stream refused, whichever reason they name; the records hold no number by reason or by site. It is a lower bound, and the message says when no record holds one. The three reasons that end in `_unwritten` count renderer processes: each ended, by a crash or before it answered, with [counts it still held](native-stream-end-v1.md#the-last-counts). |
| `sample_policy_excluded` | Severity `info`: the session's own sample policy left executions out before they took a sample slot, with `category`, `reason` (it ends in `_filtered`) and `count`: windows, with `stream_executions_left_out` as above, or for a `_browser_filtered` reason records. Not a gap. |
| `broker_refusal` | Severity `error`: the broker refused `count` records of `category` at validation, for `reason`, the first check they failed ([broker refusal v1](broker-refusal-v1.md#reasons)). Each is lost except for the `broker_refusal` record in its place. A capture bug. |
| `browser_internal_excluded` | Capture counted `chrome:`, `devtools:` and other browser-internal requests, requests WebUI renderers sent (`webui_request`), or WebUI renderers, instead of recording them; `count` is the requests. Not a gap. |
| `no_tab_traffic_excluded` | Capture counted extension-worker requests, DevTools loads, requests of service workers no page used in this browser, and browser-initiated prefetches with no page, instead of recording them; `count` is the requests. Not a gap. `REB_CAPTURE_EXTENSION_TRAFFIC=1` records the extension requests instead. |
| `memory_cache_reuse_not_recorded` | Renderers from an earlier build counted memory-cache reuses past their 4,096 records per capture configuration instead of recording them; `count` is the reuses. Not a gap. Current renderers record every reuse, so it appears only for such evidence. Reuses in pages that are not ordinary (an SVG image's own document or a page popup), which no tab owns, are the separate `non_ordinary_page_reuse` exclusion. |
| `cors_preflight_not_recorded` | Severity `info`: `count` CORS preflights that are counted (`cors_preflight` in `exclusions`) instead of having a row. In a session without request content, and for a shared worker's requests in any session, the browser reports none, so each request and redirect that needs one by the CORS rule is counted: an upper bound, for a few of them send none ([which](native-network-v3.md#preflights-that-are-counted)). The rest were sent for a request that has no record. Not a gap. Every other preflight is a row with initiator `preflight` ([contract](native-network-v3.md#cors-preflights)). |
| `connections_not_recorded` | Severity `info`: no `websocket_recorder` record, so this browser did not look for WebSocket, WebTransport and WebRTC connections (or, when it recorded the first, not for the last two), and the session cannot say there were none. |
| `connections_counted_only` | Severity `info`: `count` WebTransport and WebRTC connections were opened. The capture counts them and records neither their messages nor their addresses. |
| `websocket_messages_lost` | Severity `warning`: `count` WebSocket messages are not stored whole. The message says how many segments of the logs are not there. |
| `response_bodies_not_observed` | `count` responses never reached the browser proxy, so their bodies are not retained under their own request: the message counts those a service worker served whose answer has no record, those reused from the memory cache and those answered in the renderer. Traffic links a reuse to the request whose response it reused, and a service worker answer to the worker's own fetch of the same URL, where those were retained. |
| `response_snapshots_withheld` | `count` response bodies had a snapshot withheld while they arrived: one body's snapshots together copy at most four times what it kept plus 64 MiB, so their newest snapshot is older than the schedule would make it ([partial bodies](native-network-v3.md#partial-bodies)). Older sessions also withheld snapshots at their response body budget's shares. The body itself is retained whole when it ends. |
| `network_tab_unresolved` | Severity `error`: `count` request rows have no tab, and the message counts them by reason. A capture bug; `request_tabs.unresolved_requests` names up to 16 by `process_id` and `request_id`, each with its `reason`. |
| `network_tab_no_document` | Severity `warning`: `count` request rows come from a context with no parent document (a shared storage worklet), which the capture does not link; their reason is `no_document`. |
| `malformed_lines` | Severity `warning`: `count` stored lines are not valid events, so no count includes them. The message names the bytes of the first three; the records around them are read. |
| `events_unreadable` | Severity `error`: the event index could not be brought up to its store, for a full disk or a read error, so the counts cover the store before it and `events.scope` is `stopped`. |
| `artifact_manifest_unreadable` | Severity `error`: the same for the artifact manifest; `artifacts.scope` is `stopped`. |
| `artifact_manifest_damaged` | Severity `warning`: `count` manifest lines are no valid record or repeat an artifact ID, so no count includes them. The message names the bytes of the first three. Every other artifact is read as ever; a read by an ID that is there twice is refused with code `artifact_integrity`. |
| `script_text_missing` | Severity `warning`: the text of some compiled scripts is not in the session, one check per `reason` ([native compiled scripts v3](native-compiled-scripts-v3.md#join-and-missing-text)). `not_permitted`, `transfer_backlog`, `unavailable`, `source_budget` and `too_large` count `script_compiled` records whose retention says no text was kept. `queued_text_missing` counts distinct texts a record says were sent to the artifact receiver that no stored source or response body has by SHA-256, and `network_body_missing` distinct texts a record says the network service's response body carries that no stored body or source has. |
| `script_join_limited` | The text join looked up only `checked` of the distinct texts the records claim (it checks up to 100,000 per read); the rest are counted as neither found nor missing. |
| `script_join_indexing` | The artifact manifest is still being indexed, so a text counted missing may still be found; read again shortly. |
| `js_dispatch_sites_left_out` | Severity `warning`: the launcher left `count` JavaScript dispatch sites out because this Brave was built before their shapes (`indexed-read`, `compare-chain`) could be armed. They leave no record and no gap, so their silence says nothing about whether that code ran. The launcher passes the count as `--session-js-dispatch-left-out`; a stored session opened later does not have it. |
| `js_dispatch_workers_unsupported` | Severity `warning`: this Brave was built before Chromium patch `0073`, so JavaScript dispatch sites are armed in documents only. A worker or worklet that runs one leaves no record and no gap. The launcher passes `--session-js-dispatch-workers browser-unsupported`; a stored session opened later does not have it. |
| `js_dispatch_workers_unknown` | Severity `warning`: the launcher could not read this Brave to tell which of the two it is (`--session-js-dispatch-workers unknown`). |
| `js_dispatch_sites_quiet` | Severity `info`: `count` execution contexts compiled a script that holds an armed JavaScript dispatch site and have neither a record nor a `compiled_before_arming` gap for it; `js_dispatch_sites.contexts` names them. Not a known loss: the site may not have run ([contract](native-js-dispatch-v1.md#quiet-sites)). |
| `js_dispatch_sites_compile_not_recorded` | Severity `info`: `count` armed sites are in a script whose text the session stores, with no recorded compile, no record and no `compiled_before_arming` gap; `js_dispatch_sites.stored_without_compile` lists them. Nothing compiled it, or it compiled before capture was configured in its process, which only a Brave with V8 patch `0047` marks with a gap. |
| `js_dispatch_sites_unreadable` | Severity `warning`: the session folder's armed site file cannot be read, so quiet contexts are not checked. |
| `chromium_names_of_another_version` | Severity `warning`: the session's browser is built on another major version of Chromium than the names this backend gives to Chromium's numbers (cookie reasons, priorities and schemes, referrer policies, resource types, CSP directives and network errors), and Chromium renumbers such lists, so a name can be wrong. `get_request_cookies`, `get_cookie_provenance` and `get_request_headers` repeat it as `chromium_names_note`. A session from before the launcher recorded the browser's version says nothing. |
| `summary_indexing` | The backend is still indexing a long session, so the counts cover the bytes `events.scan_end` and `artifacts.scan_end` name of `store_end`; read again shortly. |

`js_dispatch_sites` is present when the session folder holds the launcher's
copy of the armed site file. `armed` counts its sites,
`without_compiled_script` the sites whose text no `script_compiled` record
matches, `stored_without_compile` lists those of them that no gap names and
whose text the session stores all the same, and `quiet_contexts` counts the contexts of the
`js_dispatch_sites_quiet` check. `contexts` names up to 256 of them
(`contexts_omitted` counts the rest), each with its `session_id`,
`execution_context_id`, `realm` (`document` or `worker_or_worklet`),
`process_id`, `thread_id` and `site_slots`, the indexes of its quiet sites in
the file.

`response_bodies` counts every request's response body case from the request
index's rows ([request index v2](request-index-v2.md)): `cases` lists each case
with its `count` and `meaning`, such as `captured`, `partial`, `not_modified`,
`redirected`, `aborted`, `cancelled`, `unobserved`, `empty`, `service_worker`, `memory_cache`,
`failed_before_response`, `cancelled_before_response` and `blocked_by_orb`
([native network v3](native-network-v3.md#bodies-the-proxy-never-sees)).
A refused or malformed body can still name an earlier snapshot of the same
response that the receiver holds; each case's `earlier_snapshots`, and the
total beside `cases`, count those rows, which Traffic opens.
`complete` is false while the index is still reading the store. When the
index cannot answer, `available` is false with a `reason` and the rest of the
summary stands.

`connections` counts the WebSockets of the session, the messages in each
direction and what is lost of them, and the WebTransport and WebRTC connections
([native WebSocket v1](native-websocket-v1.md)). `recorded` says whether the
browser looked for WebSockets and `others_counted` whether it counted the other
two; a number nothing looked for is null, never 0. `contents` is `kept`,
`sizes_only` (a session without content) or `totals_only`.

`script_sources` counts every `script_compiled` record by kind (a WebAssembly
module is `wasm_module`), outcome (`compiled`, `syntax_error`, `blocked`,
`failed`, `validated`; a module that is not valid is `invalid`), origin
(`fetched`, `inline`, `scheduled_string`, `handler_attribute`, `javascript_url`,
`embedder`, and for a module `webassembly_compile`, `webassembly_module`,
`webassembly_instantiate`, `webassembly_streaming`,
`webassembly_embedder_compile`, `webassembly_imported`,
`webassembly_deserialized` or `webassembly_validate`) and retention, and joins each claimed text's SHA-256 to the stored sources and
response bodies: `join.stored_source` and `join.network_body` are the texts
found, `join.queued_text_missing` and `join.network_body_missing` the ones that
are not, and `causes` lists why with its meaning. Records written before
version 3 count as `compiled` with no origin (`records_without_origin`). A
session with no such record has `join` null. The join reads the digests the
event index folded, so it covers the whole session without rereading records.

`exclusions` lists those counts by class and unit; see
[native network v3](native-network-v3.md#browser-internal-exclusion).
`request_tabs` counts request rows, the ones under an extension
(`extension_rows`) and the ones without an owner, by reason
(`unresolved_reasons`: `document_frame`, `worker`, `no_document`, `no_frame`,
`browser_factory`, `no_loader_kind` or `no_start`); see
[request owners and tabs](native-network-v3.md#request-owners-and-tabs) and
[unresolved requests](native-network-v3.md#unresolved-requests).
The counts are folded as records arrive into the event index beside the store
(`events.jsonl.events-v1`, which also keeps the gap totals) and the artifact
lookup index beside the manifest (`manifest.jsonl.lookup-v1`), so a summary of
a session of any length reads a few rows. A read folds what was appended for
up to a second and answers from what is indexed; the background indexer folds
the rest. `events.scope` and `artifacts.scope` are `store` when every complete
record is counted, `indexing` while the index catches up (a `summary_indexing`
check says how far) and `stopped` when it cannot be brought up to its store. The summary
contains counts, identifiers and origin or `wasm://wasm/<hex>` labels only: no
payloads, URL paths or queries, source or bodies. Identifiers and origins can
still be sensitive. Its ETag is the digest of the answer's bytes, so an answer
read mid-store never revalidates as the complete one.

## Saved JavaScript invocation sites

The Origin Trace app keeps one saved set of at most 256
[native JavaScript invocation sites](native-js-invocation-v1.md#site-file)
and arms it in every capture it starts. A capture whose `session.live` is
true follows the set while it runs
([revisions](native-js-invocation-v1.md#revisions)): a saved site arms at
once and a removed one disarms. Otherwise a change applies from the next
capture. These routes name, save and list those sites; none of them changes
the open page, and a function the page compiled before its site was armed is
tracked only after a reload.

- `GET /api/js-invocation-sites/resolve` (`resolve_js_invocation_site`) takes
  an exact `session_id` and `artifact_id` and exactly one of `name` (a dotted
  name such as `window.hsw`, `hsw` or `a.b.c`) or `byte_offset` (a UTF-8 offset
  in the artifact bytes, BOM included). It returns one
  `reb-js-invocation-site-resolution-v1` document: `status: resolved` with the
  exact site entry, or `status: refused` with a `reason` and at most 32
  candidates, each with its byte offset, line, column, kind, binding and a
  short context line. It saves nothing.
- `GET /api/js-invocation-sites` (`get_js_invocation_sites`) returns the saved
  set with each site's label, source URL and session, whether this session
  retained the saved script version (`retained.state`: `matches`,
  `other_version` or `not_retained`, over every JavaScript artifact of the
  manifest with the saved bytes or URL, through its index) and whether this
  capture arms it now (`armed_in_capture`), and what this capture arms
  (`session.state`: `not_armed`, `armed`, `browser_unsupported` or
  `unreadable`, with `live`, `digests`, its slot table in `sites` with each
  slot's `armed` flag, `revision` and `revision_error`). Reading the set is
  also when a following capture publishes a change made by another writer.
- `POST /api/js-invocation-sites/actions` (`js_invocation_site_action`) takes
  `add` (the resolve inputs and an optional `label`), `remove`
  (`source_sha256` and `anchor_offset`) or `clear` with `confirm: true`. `add`
  resolves the artifact again on the server and never accepts a site from the
  caller. A refused resolution returns HTTP 200 with `added: false` and the
  resolution; a duplicate `(source_sha256, anchor_offset)` or a 257th site is
  a 409. Every action returns the updated set.

A name matches only syntax that binds it: an assignment to that identifier or
member chain (`a.b`, `a["b"]`), a `var`, `let` or `const` initializer, a
`function NAME(` declaration, or an object-literal `NAME: function(` property
or `NAME(` method, including chained assignments and properties of an object
bound to a name. `window.`, `self.` and `globalThis.` are one prefix, because
in a document's main world they are the same global object and invocation
capture never arms a worker. A bare name also matches that global property;
a prefixed name matches a top-level `var` or function declaration of a
classic script but never a local or a module declaration. Strings, templates
and comments never match, because the analysis worker reads its bounded
tree-sitter syntax tree, not text. A local variable named `window` is not told
apart from the global object, so every refusal lists candidates with context.
Zero matches list definitions whose name has the same final segment
(`candidate_relation: same_final_name`).

A position selects the innermost function whose definition contains it,
counting the head that binds it (`window.hsw=`, `var hsw=`, `hsw:`) as part of
that function. Refusals carry a reason: `no_match`, `ambiguous`,
`unsupported_function` (a bare-parameter or `async` arrow, whose anchor is not
a `(`, a generator or a class constructor), `no_function` (top-level code),
`class_initializer` (a field initializer or static block) and
`source_unavailable` (the bounded parse refused the source). The site key is
computed in the backend exactly as `tools/native-js-invocation-site.py`
computes it; both check `tools/fixtures/native-js-invocation/site-cases.json`.

The saved set is the exact `native-js-invocation-sites-v1` file at
`--js-invocation-site-store` (the app passes
`~/Library/Application Support/Origin Trace/js-invocation-sites-v1.json`;
`make live` and `make ui` use `build/sessions/js-invocation-sites-v1.json`;
agent-started sessions use their own
`~/.config/origin-trace/agent-sessions/js-invocation-sites-v1.json`, or the one
[in a session root of their own](#which-stores-a-session-uses), which a
later `start_live_session` with `js_invocation_saved_sites` arms)
plus a `js-invocation-sites-v1.labels.json` sidecar with each label, source URL
and session, which the browser never reads. Both are written atomically with
user-only permissions. An empty set has no site file. The list and resolve
routes are read-only; resolve runs the analysis worker, so like
`get_source_facts` and `list_source_fact_rows` it is listed only with
`--allow-effects`, as is the action
route.

## Error reasons and uncertain outcomes

JSON error responses retain their existing HTTP status and human `error` text,
and add `code` and bounded `details`. `ErrorCode` and `ErrorDetails` in the
OpenAPI document own these fields. Precise reasons are assigned only where the
source establishes the failure; legacy cases may use `unspecified` or a coarse
reason. Three codes name what a caller can put right when a read or a save
fails (500, or 503 while an index catches up). The `error` text names the file
and says what to do:

| Code | What failed | What to do |
| --- | --- | --- |
| `evidence_unavailable` | A file of the session is missing, cannot be read, or is a link or folder where a capture stores a file | Restore the file from another copy of the session, or give your user read access, then ask again |
| `index_unavailable` | An index made from the stores is behind them or could not be used. The evidence is whole | Ask again. If it stays so, delete the index files the text names; they are built again |
| `storage_failed` | A file the application keeps for itself (a saved document or site, an analysis, an answer in the temporary folder, the clear journal) could not be read, written or removed | Free disk space or give your user write access, then repeat the call |

A 500 that stays `unspecified` leaves a caller nothing to put right: it is a
fault of the backend, or an I/O error whose file is not known.

`session_ended` (503) says that the backend is closing, because its session ended
or it was stopped. A read that waits, such as `wait_for_events`, gets it at once,
and any other call that has no answer 1.5 seconds later gets it too. What was
recorded is kept. For an action the text adds that what it did is not known.

A deadline has one of two statuses. 408 only ever says that the request body
did not arrive in time, which is before anything was dispatched: nothing was
done. A deadline of the operation itself is 504, whose `code` and text say
whether something was done. The two are kept apart because browsers built on
Chromium, and some HTTP libraries, send a request again by themselves after a
408, a `POST` too, so an action that answers 408 after it began would be done
again. (Up to v0.6.1 both were 408. One slow live Wasm call sent by a page in
Chrome then reached its peer four to six times, once for each open connection.) Some proxies and libraries repeat 502, 503
and 504 as well: a client must not repeat an action on any of them by itself.

Interrupted command writes, missing/malformed replies, or workspace directory-sync failure after
publication can have `command_outcome_unknown`; this never proves no effect or
authorizes a retry. Dynamic failure reasons do not
replace the [advisory effects and common guards](#execution-metadata).

Invalid action bodies return schema-derived `allowed_actions` and, where
unambiguous, `missing_fields` inside details. Submitted values are not echoed.
`dialog_open` means a dialog of the page is open and nothing was sent; answer
it with `browser_action` `answer_dialog`.
`idle_backend` is an idle process. `native_capture_unavailable` means a live
backend whose native capture broker is not connected.
`live_admission` on session context uses the same distinction and adds
`not_live_capture` for demo and other non-live modes. The retired debugger
actions and their `x-reb-requires-live-target` annotations were removed with
them. A disconnected capture
broker cannot report a newly requested stop as successful
(`dependency_unavailable`). `--require-live` MCP connections refuse other tools
with `idle_backend`, `native_capture_unavailable`, or `state_conflict` before
dispatch. `get_session_context` remains readable on that connection until the
endpoint file or instance identity changes, which retires the connection
instead of retargeting the call.

Analyst, JWT Decoder and native Console application failures can remain HTTP
200. Inspect their existing `ok`, `outcome`, `status` or `runtime.status` fields
as well as their added reason. Success results are unchanged.

For structured CLI errors, `reb-api call ... --json-errors` prints a bounded
JSON object on stderr with the observed `http_status`, allowlisted `code` and
`details`, a human `error` capped at 2,048 UTF-8 bytes, and `error_truncated`.
Default stderr and successful stdout remain unchanged. Completed non-2xx
responses exit 1; body-read/size failures after non-2xx headers produce a fixed
safe JSON diagnostic and keep exit 2. Preflight/connection failures before
headers retain ordinary CLI diagnostics and exit 2, with no invented status.
The flag conflicts with `--show-headers`; neither headers nor arbitrary body
fields are included. HTTP 200 application failures still use stdout and exit 0.
Error bodies are read up to 64 MiB, and successful bodies stream whole;
commands are never automatically retried.

## Analysis definitions and reviewed sources

`GET /api/analysis/catalog` (`reb-api call get_analysis_catalog --base-url URL`)
returns the embedded current VM profile and digest, every structural/static/runtime
rule ID and weight, and reviewed source IDs, primary URLs, revisions, applicability,
limitations, and reuse status. `reb-api describe get_analysis_catalog` works
offline and includes the complete response schema and advisory execution metadata.
The closed response has at most 64 rules and 32 source records; a regression gate
keeps the actual embedded response below 128 KiB. It takes no parameters and needs
no evidence store, browser, worker, or network source access.

Match a generated document's producer ID/version to `current_producer` and its
`profile_digest` to `current_profile_digest` before using these definitions.
Build identity is not recorded, so matching metadata does not prove the same binary. Older v1 profile shapes remain accepted by their existing
schema, but historical definitions are not included or revalidated. Static relevance
weights were not included in that historical profile projection; the catalog exposes
them without changing existing analysis identity. Neither value alone is a full analyzer identity.
`catalog_digest` is SHA-256 of canonical sorted-key JSON excluding itself, using the
existing VM canonicalization. It changes with source/definition metadata while the
analysis profile identity stays unchanged. Neither digest nor score proves source
authenticity, accuracy, causality, or semantic equivalence.

Sources are inert metadata; this endpoint does not fetch URLs, read evidence, run
source, or write the VM cache. The [analysis catalog guide](../docs/product/analysis-catalog-v1.md)
explains evidence levels and compatibility.

## HTTP Traffic capture coverage

Retired. The shared HTTP ledger described here lived in `GET /api/debugger`
and its CDP connection, both removed. Native network evidence arrives as broker
events in [`get_events`](#native-event-window-and-summary-scope) and the
[native Traffic to VM selection](#exact-native-traffic-to-vm-selection) below.

## Exact retained Traffic request

Retired. `GET /api/network/request` (`get_network_request`) returned one
retained CDP Traffic record as `reb-network-request-v1`. Nothing produces those
records any more, so the route returns 404 and the operation is absent from
the contract. Offline client export tools still accept previously saved
`reb-network-request-v1` files.

## Authentication and locality

There is **no bearer token, API key, login, or OAuth scheme** on this HTTP API.
`security: []` is deliberate, not missing configuration. Every `/api/` request and
every POST checks the exact listening port in `Host` and permits only
`127.0.0.1`, `localhost`, or `::1`. `Sec-Fetch-Site: cross-site` is rejected.
If supplied, `Origin` must be HTTP with a local hostname and matching port,
without credentials, parameters, query or fragment, and with empty or `/` path.
A CLI can omit Origin. These are local request checks, not user identity or
remote-access authentication. The default bind is 127.0.0.1; the local-only
rule is defined in [`SAFETY.md`](../SAFETY.md).
The client rejects redirects, so a response cannot send a request to a
different host or local service.

The native broker's socket token belongs to a **different transport**. The
macOS `WKURLSchemeHandler`, C++/Unix sockets, worker stdin/stdout
protocols and static UI assets are not OpenAPI HTTP endpoints. Native custom
scheme behavior is not guaranteed to match the Rust backend in every detail.

## Contract coverage and known gaps

The specification describes current HTTP API routes, query parameters,
body-size ceilings, conditional responses and known application errors. Trace,
request-signal, evidence package, owned opcode experiment and VM schemas are
embedded from their versioned protocol files so the OpenAPI document is
portable. Update embedded schemas whenever their versioned source changes. A
backend test pairs every embedded component copy with its `*.schema.json` file
and fails when a copy differs from its file in anything but `$schema`, `$id`,
`x-source` and `x-reb-content`, descriptions included. `x-reb-content` says
what `reb-api mcp` may show, so it goes in the copy and never in the protocol
file, which describes the data alone. The test finds new copies by `x-source`,
title or the root's property and required sets, so a new copy should carry
`x-source`; a copy embedded under another schema's `$defs`, such as the
dispatch classification, is checked by its own test
(`dispatch_classification_contract_copies_match_the_standalone_schema`).
The VM HTTP response additionally allows its actual optional `selection` and
`results_view` fields.

The action routes are multiplexed, not invented REST resources:

- Capture has exact stop and confirmed-clear shapes. Clear requires capture to
  be stopped and does not remove artifact files.
- Decoder has four discriminated actions and result schemas. JWT `ok=false`
  may be an HTTP 200 result, so inspect application outcomes.
- Collection and Analyst replacement share the
  [cooperative writer lease](workspace-writer-lease-v1.md), use optimistic
  `expected_generation` and full documents. Stale generations return 409. Tree integrity, uniqueness,
  forbidden headers and aggregate UTF-8 limits remain runtime validations.
  A replacement answers with the stored state and the ETag that the next read of
  it sends, so a conditional read after a save is a 304.
- Analyst execution requires the current saved JavaScript script and explicit
  confirmation. Protocol 2 names the selected artifact by `artifact_id` and
  `sha256`; the host reads the whole stored artifact, verifies it, and refuses
  non-source kinds (400) and a changed SHA-256 (409). Only the stored record
  says whether the artifact is sensitive, so the host checks at run time: a
  sensitive artifact without `confirmed_sensitive=true` is refused with 400
  `confirmation_required` and `details.confirmation: "confirmed_sensitive"`
  before any byte is read. A client asks the researcher and retries with the
  confirmation; a non-sensitive artifact, or none, runs with `false`. A run has
  no deadline; dropping the request stops its helper process.

Known behavior worth preserving in clients:

- Invalid events/artifacts `limit`, VM `request_id`, or artifact offset/limit
  parsing returns 400. Valid signed `limit` values clamp to the operation's
  bounds; offsets and identifiers must be canonical unsigned decimals.
- At the application handler, malformed JSON, non-object bodies, invalid body
  lengths and unsupported chunked bodies return JSON 400 errors. A body read
  exceeding five seconds, plus one second per declared 16 MiB, returns 408.
  The Local Analyst and VM pack routes instead parse their body as it
  arrives, so it is held once, as its parsed value, and their
  `x-max-body-bytes` is 2^53 - 1, no practical bound. Their deadline follows
  what arrived: five seconds plus one per 16 MiB received, not counting time
  the parser takes, so a client that keeps sending is never refused for its
  size and one that stalls is refused within seconds. Transport-level HTTP
  framing failures may be rejected before the application handler and have
  no JSON guarantee.
- Unknown API paths return JSON 404; unsupported methods return JSON 405.
  Every application response includes `Cache-Control: no-store` and
  `X-Content-Type-Options: nosniff`. HEAD is not an equivalent of API GET.
- GET VM analysis may write its local analysis cache. No rate-limit, pagination
  cursor, idempotency key, cancellation API for every operation, or remote auth
  exists. A connection failure or process crash has no guaranteed JSON body.
- Some size constraints are UTF-8 bytes, not characters. `x-max-utf8-bytes`
  describes those checks without misusing JSON Schema `maxLength`.

## CLI usage guidance

Use the OpenAPI operation IDs as CLI commands and pass the actual `action`
discriminator for multiplexed commands. Preserve decimal-string 64-bit IDs.
Accept whole request objects from files/stdin so quoting and nested JSON remain
predictable. Keep transport errors separate from structured `{error}` responses
and successful HTTP responses containing an application failure. Do not blindly
retry mutations after a timeout or dropped connection.

## Execution metadata

All HTTP operations and all 23 top-level request action variants carry version 1
`x-reb-execution` metadata. It is a source-owned,
static advisory catalog. It does not grant permission, verify target ownership,
report current availability, replace server validation, or prove that an action
has no additional effects. In particular, no confirmation field means only that
the current handler has no such field. Native evaluation still requires
appropriate researcher authorization under [SAFETY.md](../SAFETY.md).

One root `x-reb-execution-policy` owns the common `version: 1`, `advisory: true`,
`automatic_retry: never`, and `idempotence: unproven` rules. The CLI copies this
policy into every description and fails if it is missing or unsupported.
The `x-reb-execution-schema` reference on each operation points to the embedded
`RebExecutionMetadata` JSON Schema. The CLI includes this schema in offline
descriptions. Individual execution entries have these fields:

- `kind` is `operation`, `action`, or `action-dependent`. An action-dependent
  operation has `effects: null`; clients must resolve the exact request action.
  Missing entries, unknown actions, unsupported versions, and explicit
  `uncertainties` must never turn into a read-only or safe default.
- `effects` lists possible direct effects, not effects guaranteed to occur on
  every successful request. `state_dependent_effects` lists additional effect
  sets with human-readable `when` conditions. Both lists matter. Their absence
  is not a proof of harmlessness or a comprehensive browser/OS sandbox claim.
- `uncertainties` identifies areas needing further inspection. The native
  `runtime` action, for example, has a second `command.operation` discriminator;
  those nested commands are not individually effect-audited in this version.
- `prerequisites` contains stable descriptive `id` values and human-readable
  `condition` text. They describe relevant availability/ownership checks, not
  an executable capability evaluator or every request-validation constraint.
  The request schema and referenced handlers remain authoritative. Common
  operation and action-specific prerequisites apply together.
- `confirmations` lists exact request `field` names, `value: true`, and a
  JSON Schema 2020-12 `when` predicate over the entire request. `{}` means
  unconditional. For example, unsigned JWT creation needs
  `allow_unsigned_confirmed=true` when `algorithm` is `none`; selected-field
  capture needs `confirmed=true` when `enabled` is true. Ordinary requiredness
  and boolean types remain in the request schema.
- `state_dependent_confirmations`, when present, lists confirmations that only
  stored state decides, with the same `field` and `value: true` and a
  human-readable `when`. A predicate over the request cannot see that state,
  so listing one in `confirmations` would ask for it whenever it might apply.
  The host reads the state when the request arrives. When it holds and the
  field is not true, the request is refused with 400 `confirmation_required`
  and `details.confirmation` naming the field, before anything is read or run.
  A client asks the researcher then, or earlier when it already knows the
  state, and never sets the field by default. Analyst execution's
  `confirmed_sensitive` is the one such field: a run asks for it only when the
  stored record of its selected artifact is sensitive.
- `notes` supplies the effect scope and caveats. `sources` gives repository
  `path` and Rust `symbol` pointers for auditing, without fragile line numbers.

The common policy deliberately confers no retry permission. It is conservative
client guidance, not a claim that every operation is non-idempotent. A timeout,
failed cancellation, or dropped connection can leave effects in flight; do not
infer rollback or a no-op.

The effect vocabulary is deliberately separate from HTTP method and success:

- `analysis`: interprets or transforms supplied/captured data
- `local-state-write`: changes retained backend/session state, including caches,
  counters, watches, definitions, or result records; excludes incidental locks
  and temporary response allocations
- `filesystem-write`: creates, replaces, truncates, or removes local files or
  directories, including analysis caches and temporary snapshots/profiles
- `browser-control`: sends browser/debugger commands or changes its attachment,
  execution, instrumentation, or native bridge state; a source-fetch command
  can have this label even without page mutation
- `disposable-target-mutation`: changes an owned experiment/native-console
  target, context, page, or its instrumentation; the label is not proof that
  arbitrary downstream page code stays within any authorization boundary
- `live-target-mutation`: changes the exact captured document explicitly selected
  and authorized for live Console commands; this is not a disposable context
  or a read-only evaluation guarantee
- `code-execution`: evaluates expressions, executes supplied scripts or helper
  JavaScript, or enables subsequent target execution; static parsing/decoding
  alone is `analysis`
- `network-access`: possible target/external HTTP(S) requests or requests caused
  by page code, navigation, reload, or replay; ordinary local API, CDP, socket,
  and helper transport is excluded, so this is not a network-isolation claim
- `process-launch` / `process-stop`: starts or terminates owned helpers,
  transports, browser processes, or capture services
- `data-discard`: removes or replaces retained data, definitions, results,
  browser state, or files; it does not mean every removal is permanent
- `sensitive-capture`: explicitly changes selected-value capture that may
  process sensitive request content; the label is not a complete privacy review

Effects include later work explicitly enabled by an action. Independently running capture and
unrelated background refresh are not attributed to an evidence GET. Browser
internals, target code, partial failures, and raced state can introduce effects
that static metadata cannot establish. Check the uncertainty and condition text.

Important distinctions captured by the catalog:

- VM GET can write its analysis cache. Native-console GET can retire a
  poisoned session, stop processes, and delete its temporary profile.
- Capture clear truncates stored records after capture stops, while leaving
  artifact files. Workspace replacements and clear-history actions discard
  data even when they do not touch the live target.

`describe --action` fails explicitly if the chosen action lacks supported
metadata. It retains the operation extension and adds the selected entry under
`x-reb-selected-action-execution`; it does not overwrite locality, body limits,
or common prerequisites. `call` and backend dispatch do not consult this catalog
for authorization or retry, and this change adds no runtime capabilities.

## Maintain and validate

Run `make lint`, `make check`, `make e2e`, `make sanitize`, and `git diff --check`
as the repository handoff gate. The HTTP tests validate actual response bodies,
statuses, declared headers, conditional responses and artifact chunks against
the embedded specification, including invalid-input cases. These local tests
do not establish live browser or native-app coverage. Run
`apps/origin-trace-backend/target/debug/reb-api list` to confirm the client loads
the contract. Validate the document with an OpenAPI 3.1-capable tool.
When changing the server, update the spec in the same change. Never update a
schema to claim an endpoint or authorization mechanism that is not implemented.

## Inert evidence package validation

`POST /api/evidence/packages/validate` (`validate_evidence_package`) accepts a
supplied package of any size directly. It returns `valid`, `invalid`, or
`unsupported` validation data with `origin: untrusted_input` and
`authenticity: not_established`; HTTP 200 alone does not imply validity.
Duplicate JSON keys are rejected before HTTP or CLI materialization. See
[Evidence Package v1](evidence-package-v1.md) for the closed metadata schema,
canonical serialization/digest, nesting depth, safe issues, and provenance boundaries.
No source store or artifact content is accessed, and no export is implied.


## Guarded evidence package export

`POST /api/evidence/packages/export` (`export_evidence_package`) reads an exact
event/artifact selection of any size from the configured local stores. It requires
updated producer guard files and stopped relevant writers, fully scans requested
sources, verifies complete selected blobs, and emits closed metadata with honest
coverage and unknown historical provenance. Empty selection reads no sources.
No capture control, raw content export, helper execution or automatic retry is
included. Source/guard aliases and unsafe store permissions fail closed.

Use `reb-api call export_evidence_package --body-file selection.json --output
selected.reb-evidence.json` with the usual endpoint option. See
[Evidence Package v1](evidence-package-v1.md#selected-stopped-store-export) for
request shape, safe persistence, resources, lease compatibility and stable
error reasons. Backend event clear now also requires matching exclusive guards
for all existing configured outputs; legacy unguarded clear returns 503.

## Native event window and summary scope

`GET /api/events?limit=5000` returns `count`/`events` for the newest general
window and `network_events` for a separate newest network-lifecycle window.
Each array is capped by the requested limit (maximum 5,000); ordering is file
arrival order, not numeric sequence order. Network selection includes
`request_initiated`, `request_started`, `request_redirected`, `response_started`,
`response_completed`, `request_completed`, and `request_failed` with category
`network`. General event churn cannot displace this second window within the
scan budget. Neither array promises a complete request lifecycle.

The windows read at most the newest 67,108,864 bytes, plus one boundary byte.
`event_window` reports `scan_start` and `scan_end` as canonical unsigned byte
offsets (end exclusive) of the summaries' scope, `scan_limit`, separate
`events_limited` and `network_events_limited` flags, and `next_before`. A
cut-through record prefix is omitted, not parsed as a new record.

The summaries cover the whole store. The event index
(`events.jsonl.events-v1`, layout `reb-event-index-v1/24`) folds every appended
record into per-stream sequence bounds, the drop total, every named gap pair,
every broker refusal pair, the Wasm executions each stream's windows refused,
every `capture_stream_end` record (one row each, so every span of a stream is
kept) and the unreadable-line count, so a poll reads them without scanning the
store. Once the index has caught up, `scope` is `"store"`, `scan_start` is
`"0"` and `scan_end` is where the index ends, which can be far past
`scan_limit`; both windows then end at that same record boundary, so a record
counted is a record the windows could show. The index reads only complete
lines, as the request list does, so a final record without its newline is
still being written and appears once the newline is. While the index catches up, the
summaries cover the scanned tail: `"bounded_tail"` excludes an older prefix, even
if fewer than 5,000 rows remain. A store no larger than `scan_limit` is
`"store"` either way. `next_before` is the start of the oldest event the answer
holds, or of the scanned tail, when older records exist: `before=next_before`
reads them, newest first, with the filtered-read cursor below. It is null when
the events reach the start of the store.

A stored line that is not a valid event is skipped and counted in
`malformed_lines`, so one damaged record cannot fail every poll. A tail still
being written is omitted and not counted.

`sequence_gaps` and `queue_drops` are canonical unsigned decimal strings over
validated records in this declared scope; with `scope: "store"` they are
session totals. Sequence gaps count absent IDs between the minimum and maximum observed sequence
within each session/process in the stated scope. Late ACK-delayed arrivals close
holes; duplicates do not create gaps. Unknown prefixes and tails are not counted.
The native broker retains bounded missing intervals independently of its event
ring; `sequence_tracking_evictions` reports lost tracking coverage when that
budget is exhausted, rather than freezing speculative losses.
A gap marker whose payload names a producer's reason is a declared omission: it
is counted in `named_gaps` alone and is no queue drop. (API version 1.0.0 also
counted each as one queue drop.) Any other marker is a queue drop: a canonical
positive unsigned decimal payload contributes its value, anything else weighs
one. Drop totals may overlap gaps.
The respective `_saturated` flags distinguish clamping at u64 maximum.

`broker_refusals` lists every `(category, reason)` pair of the
[broker refusal](broker-refusal-v1.md) records in the same scope, in
first-seen order, with a canonical decimal `count`. A filtered read lists them
in its scan order. A refusal is neither a queue drop nor a named gap. A
refusal in the refused record's place counts that record's sequence number
as seen, so it leaves no sequence gap.

Malformed or incomplete JSON in the scanned records fails the refresh; the UI
retains its last valid data. A complete final record without a newline is valid.
The cache verifies exact overlap/boundary bytes and file identity before reuse.
The ETag of this poll, and of a filtered or paged read, is the SHA-256 of the
answer's own bytes (for a page, with what its sites depend on), so `304` means
the same bytes would be sent, however the store changed, and costs the answer
rather than a pass over the store. A record still being written does not change
the answer, so it does not change the tag.
The Rust endpoint answers this poll in every mode; stored-evidence native mode
forwards it to the bundled backend and sets only `broker_connected` and
`capture_mode`, which it folds into the ETag. A response that omits the fields is still accepted, and
the UI then resets old summaries and labels fallback counts as
visible-window-only.

### Filtered and paged reads

Any filter or cursor parameter turns `GET /api/events` into a filtered read
that bypasses the polling cache. The unfiltered route remains that polling window.
Filters combine with AND and compare stored fields exactly:

- `type` and `category`: comma-separated lowercase names, at most 16. A name
  that this version does not write is refused with 400 and the names there are,
  unless the store holds a record with it, as a recording of another version
  can. While the index is still behind the store that is not known yet, and the
  answer is 503 with the names so far: send the same read again. So an empty
  page never stands for a misspelled name;
- `session_id`, `navigation_id`, `frame_id`, `tab_id`, `process_id`,
  `artifact_id`, `request_id`, `parent_event_id`, `sequence_number`: canonical
  decimal integers. `session_id`, `process_id` and `sequence_number` together
  name one record, wherever in the store it is; a gap marker repeats the number
  of the record before it;
- `since_ns` (inclusive) and `until_ns` (exclusive) on `monotonic_time_ns`.

Without a cursor the read starts at the last complete record and returns the
newest `limit` matches in file order. Stored records are not rewritten.
`wasm_dispatch_observation` and `wasm_indirect_observation` also include
`wasm_observation` beside the hex `payload`. `status` `decoded` carries the
payload fields. A dispatch object has `function_index`, `module_byte_offset`,
`selector`, `table_count`, `sample_index`, `js_invocation_state` and
`js_invocation_id`. An indirect object has the caller fields
`function_index`, `module_byte_offset`, `sample_index`, `js_invocation_state`
and `js_invocation_id`, plus `table_index`, `slot`, `callee_function_index`
and `resolution` (`resolved`, `null`, `out-of-bounds`, `foreign`,
`unresolved`). `js_invocation_state` is the stored integer: 0 not observed,
1 none, 2 inside, 3 unknown. Version 1 decodes as not observed.
`callee_function_index` is the stored index and is 0 unless `resolution` is
`resolved`; that 0 is not a function index. `status` `invalid` carries no
fields. A payload version other than 1 or 2 is invalid in full, not returned
as a version-2 prefix: a later version stores new fields in bytes version 2
reserves. The same `{status: invalid}` object is used when the record is not
protocol 3, category `vm`, and flags 0, or when any other payload check
fails. The decode reads that record only. It does not build an opcode
workspace or open the module, so a module the detector never admits still
has rows here. It does not recover a
guest PC or a sample the payload does not store.

A valid `script_compiled` record includes `compiled_script` beside the hex
`payload` on every read that returns events: its `kind`, `outcome`, `origin`,
`retention`, V8 `script_id` (null for a compile that made no script), `sha256`
and `source_length` of the text, the `creator_script_id` and
`creator_position` that were running, the Blink `world_id`, the
`fetch_request_id` of a fetched classic script (the ID the network records
use), a handler's `handler_attribute`, `flags` and the
`lone_surrogates` the text had ([native compiled scripts
v3](native-compiled-scripts-v3.md)). A record the validators refuse has no
`compiled_script`. Versions 1 and 2 decode with a null `outcome`, `origin` and
`world_id`.

A `broker_refusal` record includes `broker_refusal` beside the hex `payload`
on every read that returns events. `status` `decoded` carries:
- `reason`, the first check the refused record failed;
- `identity`: `refused` when the header carries the refused record's place,
  `broker` when it carries the broker's own stream;
- `received_monotonic_time_ns`;
- `refused`, the refused header fields as read.

`status` `invalid` carries no fields and the record is not counted
([rules](broker-refusal-v1.md#record)).

`js_invocation_start`, `js_invocation_settle` and `js_invocation_request`
include `js_invocation` beside the hex `payload`, decoded with the rules of
[native JavaScript invocation](native-js-invocation-v1.md#wire-contract).
`status` `decoded` adds `kind` and that record's fields:

| `kind` | Fields |
| --- | --- |
| `start` | `site_slot`, `invocation_id`, `parent_invocation_id` (0 for none), `parent_unknown`, `argument_count`, `script_id`, `anchor_offset` (UTF-16), `source_sha256`, `site_sample_index` (the call's ordinal among its site's calls; a version 1 record's budget index), `sample_index` (null for version 2), `document_id` |
| `settle` | `site_slot`, `invocation_id`, `fulfilled`, `via` (`sync_return`, `sync_throw` or `promise`), `value_kind`, `value_length`, `digest_state` (`not_requested`, `present`, `not_digestible`, `too_large` or `unavailable`), `document_id` |
| `request` | `inside`, `invocation_id` (0 exactly when `inside` is false), `request_id` |

`value_kind` names wire kinds 1 to 14 in order: `integer`, `number` (not an
integer), `string`, `symbol`, `undefined`, `null`, `boolean`, `bigint`,
`object` (any other object), `function`, `array`, `array_buffer`,
`array_buffer_view` (a typed array or `DataView`) and `promise`. Integers of
32 bits or fewer are JSON numbers, so `invocation_id` equals the
`wasm_observation.js_invocation_id` of the Wasm records that ran inside the
call; `document_id` and `request_id` are canonical decimal strings. An
invocation is `(session_id, process_id, invocation_id)`. Order its records by
`sequence_number` within that process, not by file order or time.
`script_id` and `anchor_offset` name the called function the way a stack
frame does. `inside: false` means a request started with no script on the
stack while some admitted invocation had not settled, so which one is unknown.
No settled-value digest is decoded: `digest_state` says only whether the
session retained one, which the
[value-flow join](native-js-invocation-v1.md#identity-and-relations) reads
from the stored record ([sensitive capture](../SAFETY.md#sensitive-capture)).
`status` `invalid` carries no fields. It is used when the record is not
protocol 3, category `vm` and flags 0 with an untruncated 128-byte hex payload
and zero artifact, parent and navigation IDs, when the payload version is not
1, and when any other wire rule fails.

Events carry no site label. `site_slot` is the index in the site file the
session armed, and `source_sha256` with `anchor_offset` is that site's key.
`get_js_invocation_sites` lists that file in `session.sites` in slot order,
each entry with the same key, its `label` and its `source_url`; join on the
key. The label comes from the saved set the backend started with, or is
`Unlabeled function`. A backend that the session's launcher did not start,
such as a later backend over the same store, reports `session.state`
`not_armed` with no sites, and the slot number is the only name.

The unfiltered polling window adds the same objects. `before=OFFSET`
continues backward and `after=OFFSET` reads forward from a record boundary.
Each response adds `query` with the applied `filters`, `direction`,
`returned`, `store_end`, `limited`, `budget_exhausted`, `next_before` (null at
the start of the store) and
`next_after`. A page stops at `limit` matches or after 64 MiB of records, so
pass the cursor on to continue. A record without its newline is still being
written and is not returned until it is complete. `event_window.scope` is
`bounded_range` unless the read covered the whole store. Gap fields describe
only the scanned range. Records are not stored in sequence order, so a number
stored outside that range counts as absent: `sequence_gaps` there is not a loss
count. The session summary and the completeness record count the whole store. `network_events` is empty: select network records with
`category=network`.

Cursors are byte offsets of record boundaries in this backend's store. An offset
past the end or inside a record returns 400. They do not survive a clear or a
different store. An unknown query parameter returns 400 on the filtered and the
unfiltered route, so a misspelled filter cannot return unfiltered records.

`GET /api/artifacts` takes `kind`, `artifact_id`, `session_id`,
`navigation_id`, `frame_id`, `execution_context_id`, `sha256` and `host`
(case-insensitive URL host), with the same `after` and `before` cursors over
`manifest.jsonl`. A `kind` is one of the fixed list in the contract, which the
store validates as well, so another one is refused with 400 and that list. Records keep the public fields of the unfiltered route. A line
of the scanned range that is no valid record, or repeats an artifact ID already
read in it, is left out and counted in `query.malformed_lines`. A script or
module that was [cut short](native-network-v3.md#scripts-and-modules-cut-short)
has `completion`, here and wherever an answer names it. Wasm
modules usually have a `wasm://wasm/<hex>` URL, so select them with `kind=wasm`
or `frame_id`, not `host`.

The Rust backend serves these reads. The native stored-evidence `reb://` reader
serves the unfiltered window itself and passes filtered reads to the bundled
backend.

### Waiting for events

`GET /api/events/wait` (`wait_for_events`) takes the same filters, `after`,
`limit` (default 100) and `timeout_ms` (1 to 60,000, default 10,000). It
returns as soon as a complete record after the cursor matches, in the filtered
`get_events` shape plus `wait` with `timed_out`, `timeout_ms` and `waited_ms`.
Without `after` it waits only for records written after the call starts. On a
timeout it returns no events and `query.next_after`, which is the `after` for
the next wait. `event_window` covers every byte read while waiting. The server
checks the store length every 200 ms and holds no reader between checks. At
most eight reads wait at once on one session, over all its clients: these waits,
and reads of the request index and of a recording with `wait_ms` that are not
ready within a moment. A ninth returns 503 `resource_limit`, which says so: send
it again when one of the eight ends. Waiting changes nothing in the browser or
the stores.

### Session request index

`GET /api/requests` (`get_requests`) pages one row per network request of the
whole session, from an index the backend folds incrementally from the event
store and keeps beside it as a private sidecar. `total`, `matching` and the tab
and domain `facets` are exact for the indexed bytes; filters (`tab_id`,
`domain`, `type`, `failed`, `invert`, `hide_internal`, `third_party`, `from_ns`,
`to_ns`), the Traffic filter grammar (`q`) and sort cover every request, and
`offset` with `through` pages the same requests, whose fields stay live. Rows carry recorded sizes, MIME type,
protocol and initiator class; the answer adds matching sizes and a start
timeline.

The index follows the store in the background, so an answer can be behind it,
right after a page finished or while a large store is first indexed. It then has
`index.complete: false` and a top-level `incomplete` sentence, and its rows and
counts miss records. `wait_ms` (0 to 60,000, default 0) waits on the server
until the index has read the store up to its end as of the call, then answers;
it returns as soon as that is true. The answer then has `index.wait` with
`timed_out`, `timeout_ms`, `waited_ms` and `target_end`. A wait that ran out
answers with what is indexed, still says `incomplete`, and has no ETag. Records
written after the call are not waited for, so while capture runs
`index.complete` can be false after a wait that did not time out. These waits
and `wait_for_events` share eight slots; a ninth returns 503 `resource_limit`.
An index that is there within 250 ms takes no slot.
Waiting folds the index, which changes nothing in the browser or the stores.
`reb-api mcp` returns `incomplete` again as its own text block, and adds the
wait to the client timeout.

Each row names its root event and the
`session_id`, `process_id` and `request_id` members whose records form it, so
`get_events` with `category=network`, `after=first_offset` and the member's
`records` as `limit` reads them. The
contract, bounds and invalidation rules are in
[request-index-v2.md](request-index-v2.md). The `reb://` stored-evidence
workspace answers it through the bundled backend.

### WebSockets

A WebSocket is a row of `get_requests` with type `socket`
([native WebSocket v1](native-websocket-v1.md), [request index v2](request-index-v2.md#websockets)).
Its `socket` says how it stands, who closed it, and how many messages and bytes
went each way. `connections` in every answer says whether the browser of the
session looked for WebSockets, and `type=socket` without that adds an
`incomplete` sentence, so an empty list is never read as "none".

| Operation | Answers |
| --- | --- |
| `GET /api/websocket` (`get_websocket`) | One connection: its row, the handshake, every close and failure with its reason in order, the count of ping and pong frames, and the segments of its log that are not stored |
| `GET /api/websocket/messages` (`get_websocket_messages`) | Its messages, sent and received together in the order they passed the browser |
| `GET /api/websocket/message` (`get_websocket_message`) | One message as text, hex or base64, in pages. A content read |
| `GET /api/websocket/message/content` (`get_websocket_message_content`) | The bytes of one message, of any size |

`session_id` and `request_id` name the connection: those of the row's `root`, or
of any of its members, such as the renderer's own request. `process_id` is
needed only when two processes have a WebSocket with that request ID.

`offset` of the messages counts messages from the first one of the connection,
and `limit` is 1 to 1,000 (default 100). The records in the event store say which
messages each segment holds, so a page opens only the segments it falls into
and reads the same in the first and the last of a million messages. A message is
named by its `direction` and its `number` in that direction, from 0, which never change;
`position` is where it stands among both. Messages in a segment that is not
stored are one item with `not_stored` (the range in each direction) and `missing`
(why). A message has `complete: false` and `missing` when part of it is not
stored, or `unfinished` when all of it that came is stored and its end never
came, since the connection or its capture ended first. `wire_length` is null when
its size on the wire was not found or not observed; `wire_bytes` of the
connection is the exact sum, or null.
`preview` is the start of what it held, at most `preview_bytes` (default 256, up to
4,096); a session without content has none, and its messages say
`missing: not_kept`.

`direction`, `opcode` (`text` or `binary`), `min_size`, `max_size`, `from_ns`,
`to_ns` and `q` narrow the list. `offset` and `matching` then count matches. `q`
finds a text in any letter case in what text and binary messages held, across the
parts of a long one. A call searches for at most two seconds: `search.complete`
is false when it stopped before the end, `next_offset` is then not null, and the
next call goes on where it stopped, so `search.searched_segments` goes up with
each. A segment the store does not have yet is passed and searched once it is
there. `search.not_judged` counts messages that could not be compared because
their bytes are not stored.

A message is read only from the segments a page of it falls into, and each
segment is checked against its digest. `holes` names the bytes that are missing,
and `next_offset` goes on behind them. The content route writes a message to a
private temporary file as it reads it, so one of any size is never whole in
memory, and stops at the first hole: `X-Message-Whole` is then `false` and
`X-Message-Bytes` says how long the message was. It is `false` too, as `complete`
of `get_websocket_message` is, for a message whose end is not recorded.

A handshake can be sent twice, for a sign-in or because the reused connection had
just closed. `get_request_headers` then has a `network` block for each time, in
order, and the HAR writes the last.

A connection that is still open is read up to its newest stored segment, which
is a few seconds old. The newest messages can be there in part: `complete` is
then false and `missing` null, or an item says `not_in_store` for a segment that
is recorded and not stored yet. `resume_offset` of the messages says where to read
on later, in the same count as `offset`: before the first message that can still
change, or behind the last one. A message that is read again has the same
`direction` and `number`, and the later answer replaces the one before.
`resume_offset` is null once the connection has ended; one without an end in a
session that is over, as after a crash, keeps its number and gets nothing more.
Payloads, reasons, failure messages and sub-protocols are
[withheld](#withheld-content) without `--allow-content`; sizes, times, numbers,
codes and states are not.

### Request HAR export

`GET /api/requests/har` (`export_requests_har`) writes every row a
`get_requests` selection holds, in its order and with no row limit, as one HAR
1.2 archive (format `reb-request-har-v1` in `log._reb`). It takes the same
filter and sort parameters, or `rows` with the exact row IDs to export in their
order (Traffic's selected request); `since` and `locate` are refused. With
`offset` or `limit` it is an archive of those rows alone: it ends before the row
that would pass 116 KiB, or after one row, and `log._reb.page` has the total and
`next_offset`. The rows are fixed when the export starts, and each is written as
it is when its turn comes, with the records it got since. Requests run beside
each other, so the bytes of the event store that hold their records overlap: an
export walks them once, as far as the next rows need (64, and for a page 8 at
first), and keeps where the records of all its rows are. The archive is streamed
while each row's records are read, and each body from its artifact in 96 KiB
pieces. So memory holds those record offsets, the documents and artifact
manifest records of the next rows, one row's records and one piece of a body,
however large the body is. A store that is cleared or replaced meanwhile ends
the archive with that as its `error`: no entry is written without the records it
had. At most two exports run at once, backend maps included. A page (`limit` or
`offset`) waits for its turn, until its client leaves, so eight pages asked for
at once all come. A third whole archive is refused with 429 `resource_limit`,
since one runs for as long as its client reads. An export whose client takes
nothing for two seconds gives its place up, and waits for one when its client
reads on. When the backend fails while it writes, it breaks the transfer off and
says so in its log: status 200 was already sent, so only an answer whose
transfer ends as HTTP ends one is whole.

- Each hop is one entry. A redirect keeps its own entry with the redirect
  status and `redirectURL`, the next hop's URL. One that
  [nothing followed](native-network-v3.md#redirects-that-are-not-followed) has
  no next hop: its entry is the last, `redirectURL` still names the target, from
  its record or the `location` header (all there is of one a service worker
  answered with), and `_reb.redirect_not_followed` is true.
  A request that failed or was interrupted keeps its entry with status 0, and
  so does one still open that had no answer yet; one that had begun to answer
  has the status of that answer. `_reb.outcome` says which: `redirect`,
  `failed`, `incomplete`, `pending` for a request with no recorded end, also
  when the session ended before it did, `complete`, or `unlinked` for a row with
  no request start to join hops to, such as a memory-cache reuse. `_reb.shields` is `blocked` or `replaced` on the final hop
  of a request Brave Shields refused or answered themselves. `_reb.blocked_reason`
  is why the page's renderer refused a request before it was sent (the row's
  field); such an entry is `unlinked` and misses no headers, since none were on
  the wire. The body of one that is no `GET` or `HEAD` is missing
  (`request_body`, `no_record`): the page may have tried to send one.
- `_reb.from_service_worker` says that a service worker had a part in the
  response, and `entry.comment` says which. Most often the worker answered, and
  the entry is `unlinked`, for nothing went to a server. When the request asked
  the server as well (`_reb.race_network`, a race) and the worker's answer is
  recorded, that answer is the entry's response, as it is the page's.
  `_reb.network_answer` then holds what the server said, or null when it gave no
  response: `status`, `mime_type`, `protocol`, `remote_address`, `headers` in
  the form of the entry's own, the sequence number of its `response_started`,
  and the artifact of its body when one was kept. Without a recorded answer of
  the worker the response is the server's.
- A hop's URL is its `request_target` child, read whole from its verified
  artifact past 116 bytes. Without request content the session kept only the
  scheme and host, and of a redirect only the host, and `_reb.url_complete` is
  false. The URL is absolute all the same, since a strict HAR reader refuses the
  whole archive over one that is not: it is what was recorded and nothing more,
  such as `https://example.test`, with `unknown:` for a scheme that was not
  recorded or not named, and `request.comment` says what it lacks.
- `httpVersion` is the protocol the final response negotiated, in the form
  HAR 1.2 shows and Firefox writes: `HTTP/1.1`, `HTTP/2` for `h2` or `HTTP/3`
  for `h3`. Readers do not know the captured tokens: ZAP drops an `h2` entry and
  mitmproxy reads it as HTTP/1.1. HAR 1.2 has no value for an unknown version. A
  request to an `http:` URL, and a response that negotiated nothing, is
  `HTTP/1.1`, as Chrome's export says too: Chromium speaks only HTTP/1.x there,
  and the capture has no status line to tell HTTP/1.0 apart. It is empty, as
  Chrome, Firefox and Safari write it, where nothing says which: on a redirect
  or an unanswered request over `https:`. `_reb.protocol` holds only what was
  captured, else null.
- Headers come from the hop's header blocks (`get_request_headers`): the
  `network` block that was sent, else the browser's provisional block,
  named in `_reb.request_headers`. Credential values are written only with
  `credential_values=1`. Below it such a header has an empty value,
  `_reb_withheld` and its byte length, and its cookies are left out.
- The request body (`request_body` payload versions 1 and 2) and the final
  response body are written when their artifacts were retained whole and
  verify. A script or Wasm response is read from the one source artifact its
  `response_started` record created. A response body that is not UTF-8 is
  base64 (`content.encoding`), and a request body that is not is in
  `postData._reb_base64`. `content.size` is the decoded length of the text.
- A request's body is recorded once, at its start. A redirect that kept the
  method sent it again, so its hop repeats it with `_reb.request_body_hop` 0;
  one that changed the method to GET has `no_body`.
- `_reb.request_body` is the body's state: `no_body`, `empty`, `captured`, or
  why it was not kept (the [record's states](native-network-v3.md#record)),
  with `no_record` when the session has no body record of the request and
  `malformed` when no known payload version explains it. `_reb.response_body`
  is the response's [body case](native-network-v3.md#bodies-the-proxy-never-sees).
  `request_body_artifact_id` and `response_body_artifact_id` name the bytes.
  No record says what body a CORS preflight's answer had, so it is missing
  (`response_body`, `preflight`) unless the status (204, 205 or 304) or a
  recorded `Content-Length` of 0 says that it had none.
- The entry of a [WebSocket](native-websocket-v1.md) has `_resourceType`
  `websocket` and `_webSocketMessages`, the form Chrome's export uses and other
  tools read: every message in order with its `type` (`send` or `receive`),
  `time` in seconds, `opcode` (1 text, 2 binary) and `data`, the text or the
  base64 of the bytes. `_reb_number` is its number among those of its direction.
  A message that is not whole ends where its stored bytes do and has its length
  in `_reb_length` and the reason in `_reb_missing`: `not_kept` in a session
  without contents, `unfinished` when its end is not recorded, or why its bytes
  are not stored. One the store lacks is not listed, so the numbers step past it.
  `_reb.missing` has the part `websocket_messages` once with each of these
  reasons, so an archive with a message that was cut is not `complete`.
  `_reb.websocket` is the connection as `get_requests` describes it. Each
  segment of the log is checked against its record before the entry is written,
  and one is in memory at a time, so a message of any size and any number of
  them are written. `log._reb.index.websockets_recorded` is false when the
  browser of the session did not record WebSockets: an archive without one then
  does not say there was none.
- `_reb.missing` lists what the entry does not hold as it was on the wire, each
  with its `part` (`url`, `request_headers`, `request_body`,
  `response_headers`, `response_body`, `websocket_messages`, or `network_answer` for
  the headers of that field), a `reason`, and the `artifact_id` of what was kept,
  if any. A reason is a body state or case;
  `artifact_missing`, `artifact_mismatch` (its bytes no longer have their size
  or SHA-256) or `artifact_unreadable`; `source_artifact_missing` or
  `source_artifact_ambiguous`; `host_only`, `target_cut` or `scheme_unknown` for
  a URL;
  `credential_values_withheld`; or, for headers, a block's state or
  `network_block_<reason>` when the network service never reported a block that
  may have been sent, so the browser's provisional one stands. A body that
  stopped early (`partial`, `aborted`, `cancelled`, or `unobserved` when its end
  was not seen) is written as far as it came and is listed too. `content.comment`, `postData.comment` and
  `request.comment` repeat it for readers that skip `_reb`.
- `log._reb.missing` counts those entries by part and reason, and
  `incomplete_entries` the entries that miss anything. `log._reb.complete` is
  true only when nothing is missing, no error ended the export and the index
  had read the whole store and every record of it: `index.malformed_records`
  counts those it could not read, any of which may have been a request's.
- Native capture keeps a monotonic clock only. `startedDateTime` is that
  clock written as an offset from the Unix epoch, exact in order and spacing
  and not a calendar date, and `log.comment` says so.
- The status line is sent before the rows are read. A failure after it closes
  the archive as valid JSON with `log._reb.complete` false and
  `log._reb.error`, which is null when every selected row was written. An
  artifact is checked against its size and SHA-256 before its body is written;
  one that changes between that check and the end of its body is such a failure.

Through MCP it is a content read, listed only with `--allow-content`, which
also passes `credential_values=1` and asks for 50 rows at a time. Each page is a
complete archive of its rows.

### Backend map

`GET /api/backend-map` (`get_backend_map`, format `reb-backend-map-v1`) guesses
the site's backend from the traffic the session captured. It takes the same
selection as the HAR export (filters and sort with no page, or `rows`) and reads
the rows through the same walk and exact joins, one row's records at a time. It
shares the export's two places: with both taken, a map waits for its turn for as
long as its `wait_ms`, and is then, or without `wait_ms` at once, refused with
429 `resource_limit`. A map that is made needs no place, so its parts are read
beside any export. A reader that goes away stops the walk and frees its permit,
and the next map goes on from the parts that were done. The first map of a long
session reads every row and every script, so a request can bound its wait with
`wait_ms` as one of the [VM analysis](#vm-analysis-runs) does: it answers 202
with `status: running` and `progress` (`request_index`, `requests`, `scripts`),
and the map goes on and is kept for the next request with the same selection,
once, with `store_changed: true` and `analyzed_up_to_ms` when the session has
recorded more since. Such a map first reads the request index on to the end of
the store, so it is of the whole session; one without `wait_ms` is of what the
index has read (`coverage`). `reb-api mcp` passes 10,000. It sends no request
and looks nothing up. The map is kept by the read's ETag, so an unchanged
session answers 304 to `If-None-Match` and a repeated read reuses it. What it
found in every 32 neighbouring rows and in each script is a part that is kept as
well, so the map of a session that has grown reads only the rows that are new or
have changed. Design and rule review: [Backend map
v1](../docs/product/backend-map-v1.md).

- Every hop is matched against the embedded, reviewed rule set
  (`reb-backend-signatures-v1`, `apps/origin-trace-backend/assets/backend-signatures.json`).
  A signal reads one of: a response or request header (by name, name prefix
  or value pattern), a cookie name, the host, the path, a query name, the
  response or request body (with a MIME pattern), the HTTP version, or the
  remote address against bundled provider ranges
  (`reb-backend-ip-ranges-v1`, regenerated by `tools/update-backend-ip-ranges.py`).
- Credential values never reach a rule. Cookie names are taken from `Cookie`
  and `Set-Cookie` and their values dropped, and every value of a
  credential-named header (the `get_request_headers` rule) is dropped before
  matching. A rule may return only a short plain token it captured
  (`^[A-Za-z0-9][A-Za-z0-9._:+/-]{0,47}$`), such as an edge region, POP,
  version or project reference. A longer capture is counted in
  `coverage.captures_refused`, never returned. Whole header values are not
  returned, since values such as `x-vercel-id` carry request IDs.
- `technologies` lists each match with `confidence` (the sum of its distinct
  signals' weights, capped at 100; not a probability), `basis` (`direct`,
  `implied` by another technology's `implies`, or `declared`), `party`,
  `scope` and every signal with the hosts it matched. Each host gives its
  count and the first and last citation: Traffic row, request ID (absent for
  a row with no request start, such as a memory-cache reuse), hop, the
  hop's monotonic start and, for a header signal, the header name as
  captured. `scope` is `site` for evidence on a first-party host, `service`
  for a backend or third-party service seen only on its vendor's hosts, and
  `vendor` for hosting, CDN, server or framework seen only on a third party's
  hosts. First party is the approximate site of the session's top-level
  documents.
- Declared evidence is what the traffic names without contacting or sending
  it: hosts in a CSP (header or `<meta>`), Report-To, Reporting-Endpoints, NEL
  or Link header, URLs in script, page and JSON bodies, and header names in
  CORS headers. It matches host and header-name signals and alone supports at
  most 40. `declared_hosts` lists every header-named host, and a body URL's
  host only when a signal matched it or it is first party.
- `hosts` gives each contacted host's role, methods, statuses, MIME types,
  protocols, remote addresses with the provider ranges that hold them, CORS
  header names, static asset prefixes, and route templates with identifiers
  collapsed to their shape (`{int}`, `{uuid}`, `{objectid}`, `{ulid}`,
  `{hex}`, `{<prefix>_id}`, `{date}`, `{email}`, `{token}`), query names
  without values, the API style and any template the server named itself in
  `x-matched-path`, `x-nextjs-matched-path` or `x-sveltekit-routeid`.
- Scripts are kept as source artifacts, not response bodies, so after the
  rows the map reads every distinct `javascript` artifact (by SHA-256) whose
  URL is on a mapped host, whole and verified, for body signals that read
  scripts and for the URLs it names. Such a citation is
  `{artifact_id, sha256}` instead of a row; `coverage.scripts_read` and
  `scripts_unreadable` count them.
- What Brave Shields added is not read as the site's. A script artifact with
  capture origin `shields_injected`, and a `stack_script` or
  `runtime_allocating_script` copy of the same text, is left out and counted in
  `coverage.shields_scripts_left_out`. A request Shields refused is the page's
  own and stays, counted in `shields_blocked_entries`; from a stand-in Shields
  answered with only the request is read (`shields_replaced_entries`).
- Nor is what a service worker answered (`service_worker_entries`), which it may
  have made itself: only the request is read, and the server's own answer when
  the request asked both. A request the page's renderer refused stays with no
  response (`page_refused_entries`), and `preflight_entries` counts the CORS
  preflights among the entries.
- Browser pages (new tab, theme, `chrome:` resources) are not the site's
  traffic: an entry whose URL is not http, https, ws or wss, or whose host-only
  row names no network host, is skipped and counted in
  `coverage.internal_entries`.
- `coverage` counts rows, entries, entries with response headers and URLs,
  bodies read, dropped credential values and declarations, so a
  Metadata-only session (no URLs or headers) reads as one.
  `coverage.index.websockets_recorded` is false when the browser of the session
  did not record WebSockets, so a map without one does not say there was none.

Through MCP it is listed by default: it returns derived names, counts,
templates and short tokens, never a body or a credential value. Below Full
access the header token a detail was matched from (`value`) is withheld, and a
route template longer than the summary limit is replaced, as in every result.

## Recording streams

A session started with `complete_recording` keeps `recording/` beside its event
store ([contract](native-recording-stream-v1.md)). Six read-only operations
(effect `analysis`, listed at every permission level) read it through the
reader in `apps/origin-trace-backend/src/recording_stream/`. The answers carry
no source, bytecode, module bytes or values. A Wasm function is named by its
module's SHA-256 (`get_artifacts` filters on `sha256`), module number, function
index and module offset; a JavaScript function by its number, script, literal
and source range, a step by bytecode offset and source position. The stream
keeps the values behind the content permission, and a step list never shows one.

A request never waits for an index. The reader indexes each stream in the
background (`recording-index/<stream>.sqlite` beside `recording/`, user-only)
and every answer carries `index` (`words`, `indexed_words`, `indexed_steps`,
`checkpoints`, `complete`, `error`) so a caller sees how much of the stream the
counts cover. `error` is the first place a damaged stream cannot be read, with
the reason: the counts end there, though `complete` says the index will not
grow. It also names a chunk file that is gone or is not what the manifest lists
(reason `container`), so a list that is empty for that never reads as "nothing
ran". A stream still being written is read up to the last word it holds.
`persist_error` is there when the index could not be kept beside the recording
and says why.

The stream is the only authority, so an index is never trusted for what it
says about itself. On open the reader compares what the index recorded about its
source with the stream now in that place: the manifest's name for the stream, a
digest of the first words, a digest of the words before the last checkpoint, the
digest of every closed chunk inside the indexed part, and that the stream has
not got shorter. An index that is missing, from another version or fails any of
them is thrown away and built again from the stream. So is one that is damaged,
cut off or half written, when it is opened or, for damage that only a later read
reaches, before that read is answered. Where the session folder is read-only or
its disk is full, the index is kept in a private temporary directory, or in
memory, for as long as the backend runs, and starts from the one the folder has.

The files of a recording can change after its index was opened, so every answer
first compares the size, times and inode of each chunk file with those the index
was built from. One that changed is hashed again: with the digest it had the
index stands, and with another the index is thrown away and `error` and
condition 2 name the chunk. An answer that would need more than a second of
hashing is 409 `state_conflict` and says to ask again. When `recording/` or its manifest is gone while
`recording-verification.json` says there was one, `list_recording_streams` is
`not_complete` and names it, never `recorded: false`, and the other reads
answer 422 with the same reason. A recording that was
replaced in the same folder, longer or shorter, therefore never answers `whole`
from the old one. While a rebuilt index has no checkpoint yet
(`index.checkpoints` 0), a request reads from the start of the stream, so it
answers from what is indexed like any other.

Steps follow the executor of the stream, not the Wasm text format: every
instruction that runs is one step, the structure instructions included, as the
[contract](native-recording-stream-v1.md) states under "What a step is". A tail
call is one step whose callee takes the caller's place. The stand-in the stream
keeps for a tail-called host function counts as no Wasm frame and owns nothing,
so it is never in `frames`, `depth` or the frame count a trap or stop record
must agree with.

A stream says itself whether it holds steps. `records` is `steps_and_inputs`,
`inputs_only` for a light stream, or `null` while its first words are not read.
A light stream is never `whole` and its recording is never `complete`: read to
its end with every input held, its verdict is `inputs_complete`, and so is the
recording's (`inputs_complete_streams` counts them) when nothing else failed. The
five operations below that read steps or counts of steps
(`get_recording_functions`, `get_recording_steps`,
`get_recording_site_executions`, `get_recording_dispatchers` and
`locate_recording_event`) answer a light stream with 409 `state_conflict` from its
first word on, never with an empty list: "no steps" would read as "nothing ran".
The message names a replay of the recording as the way to get them.

`tools/replay-recording.py` leaves such a [replay](../docs/product/replay-tool-v1.md#beside-the-session)
in `recording-replays/<n>/` beside `recording/`. Every operation below but
`locate_recording_event` takes `replay=<n>` and then reads the stream that replay
wrote, which has every step, in place of the recording. The answer has `replay`: `number`, `derived` (always true:
nothing in the answer was captured from the page), `verdict`, `recorded_stream` and
`agreed_to_word`, the word of the recorded stream up to which the replay agreed with
it. An answer without `replay` is about the recording. The stream of a replay keeps
the recorded number, and its words and steps are counted anew. A replay that `failed`
or is `unfinished` answers 404, and none of these operations starts a replay. One
does, for [the states of a guest VM](#guest-vm-states).
A replay that `left` or was `refused` ran on with steps the page never took. Its
answers then have two more fields in `replay`: `proven_to_step`, the first of its own
steps not known to be what the page did (`null` while its index does not reach there),
and `proven_to_word`, the word of its own stream where that is. For a complete
recording it stands where `agreed_to_word` does. For a light one only what crossed
between the page and the browser was compared, so it is the end of the crossing before
the steps that led to the one that did not agree. Its `complete` is never true, `incomplete` says the same in words, and the
`recording` of `list_recording_streams` is `not_complete` with the reason, as it is
for one that is `matched_incomplete`. The calls a dispatcher row offers
(`sequence_call`, `source_call`) name the replay the row was read from. A stream that
replay does not hold answers 404 and names the replay that does.

- `GET /api/recording/streams` (`list_recording_streams`): `recording`, the
  verdict of the recording as a whole, and `streams`, each stream with the
  manifest state and the verdict of the five conditions of a whole stream, each
  with its state and the first failing word and bit; coverage bits (JavaScript,
  Wasm, outside inputs: whole needs the first two, and a `js_uncovered` record
  clears the JavaScript bit from the first one on, which fails condition 3 at
  that word); counts of outside input records, crossings left open and values
  the recording did not keep, no value; and `inputs`, the verdict of the
  outside inputs, apart from `whole` (below). `recorded: false` for a session without a recording. `replays` lists every
  replay beside the recording (`verdict` is `matched`, `matched_incomplete`, `left`,
  `refused`, `failed` or `unfinished`); why and where one stopped can name what the
  page held, so that stays in its files. A reason
  a stream is not whole names the place. What is wrong with the recording is wrong
  with each of its streams, so condition 1 names the first of the manifest's
  reasons and how many more `recording.incomplete` holds, and `recording.reasons`
  says a reason that streams share once, with their numbers. A kind or sub-kind of record this
  reader does not decode is a failure of condition 5 ("this reader is older than
  the recording"), never a skip, and so is a reserved field that is not 0, a second `stream_end`, any word after it, a return bit of 1, and a
  `wasm_suspend` or `wasm_unwind` that does not match the stacks the stream has
  built.
  The recording verdict is `complete` only when the manifest reads and is
  closed, lists no `incomplete` reason, lists every stream once with no unlisted
  stream folder, and every stream is whole; `not_complete` as soon as one of them
  fails (an unreadable manifest, an incomplete reason, a duplicate stream
  number, an unlisted folder, a stream not whole), and `pending` while nothing
  failed and something is undecided: a recorder still writing, a chunk whose
  digest is `null` because the chunk is still open, an index still being built,
  chunks not compared with their digests yet (condition 2 says how many; one
  answer hashes for up to two seconds, and a worker goes on). While the recorder
  runs it has a folder ready for each thread that may still start. Those hold no
  word, so they are not among `streams`: `recording.waiting_folders` lists their
  numbers. When a chunk file is gone or cut, conditions 3 to 5 are pending too:
  they say how many of the stream's words the files hold, and claim nothing about
  its end.
  A closed recording with no stream is `not_complete` (it recorded nothing; an
  open one is `pending`), never complete by having nothing to check. It answers
  as `reb-recording-verify` of the recorder does for the same folder, plus
  condition 5 for every stream, which the verifier does not check; the reader's
  tests compare the two when `REB_RECORDING_VERIFY` names a built verifier.
  The verdict names control flow and outside inputs apart, because control flow
  can be whole while some input values are marked as not held. `whole` and
  `complete` are the control flow. A stream's `inputs` has `state` `held`,
  `not_held` or `pending`: all its inputs are held when the coverage has bit 2
  and the stream has none of the six marks the contract lists (a `not kept`
  cell of any reason, an entity with flag bit 6 for content of a kind the
  contract does not describe, one with flag bit 5 for own properties the stream
  does not have, a `host_buffer` record of flag 2, a `host_read` of
  kind 7 where shared memory became visible to a second agent, and a
  `host_read` of kind 11 for crossings dropped while the recorder was writing),
  and the stream is read to its end without a failure; `pending` while nothing
  says they are not held and the stream is not read to its end. It counts the
  marks by reason (`marks_by_reason`: too_large, too_deep, too_many, accessor,
  proxy, unsupported, internal, budget, unreadable, the reasons 1 to 9 of the
  contract's `not kept` cell, and not_watched, the reason 10 only a
  `host_buffer` record names), names the word and reason of the first mark, and
  counts the entities not described (`entities_not_described`) and those with own
  properties not kept (`own_properties_not_kept`), the shared buffers (`host_read` kind 7) and
  the crossings dropped (`crossings_dropped`, the counts of the `host_read`
  records of kind 11 added up). A `SharedArrayBuffer` that no second agent sees
  is no mark. A record of more than 255 words is read in pieces, one `host_more`
  at a time, so a crossing of any size costs the memory of one piece; the pieces
  are joined by the contract's rules, and a `host_more` that follows no record
  of its kind, or one whose words did not reach a multiple of 255, or a layout
  that stops where it needs more, fails condition 4 at that word, never guessed.
  A counted list that stops short is a mark of reason 3 at the word where the
  rest should be, and a stream that ends inside a record is cut, as for any
  record. The recording's
  `inputs` is `held` when every listed stream holds all its inputs and nothing
  in the manifest (an incomplete reason, an unlisted stream folder, an unreadable
  manifest) could have lost an input record, with the marks of all streams
  added up by reason; a stream is never held by not being read. An older
  reader called a stream not whole for a value the recording did not keep; now
  that is `inputs`, not condition 5, which keeps to records the reader cannot
  read.
- `GET /api/recording/functions` (`get_recording_functions`): the functions a
  stream ran with entry and step counts, paged by `next_cursor`, filtered by
  `kind` and `id`; with `kind=wasm&id=&function=` or `kind=js&id=`, one function's
  summary: every branch site with the count of each outcome (a loop's back edge
  count is its iterations), callers and callees with counts. An outcome is 0 or
  1, the index of a `br_table` or a `switch`, or `none` for a `switch` whose
  value has no case, here and in every other recording read. The bit a
  JavaScript return leaves in the stream is no decision, so a return is no
  branch site. A JavaScript function has `source_range` (below) with the name
  its source gives it, or `source_unavailable`, and also `text_location` from
  the `js_script` record of its script:
  the blob number and SHA-256 of the whole source and of its name or URL, the
  length in UTF-16 units and the lone surrogate flag (both checked against the
  bytes of the blob), and `missing` for a script with flag 8, V8 had no source
  for it, which fails condition 3 at that record, so the stream is not whole in
  its JavaScript. The text itself is never in an answer. `line_offset` and
  `column_offset` are the origin the embedder gave the script, raw, from the
  fifth word of its record. The answer gives no file, line or column of any
  source position and does not look for a `sourceURL` comment in the text, so a
  consumer that shows a place the way V8 does applies the rules of the
  contract's "Scripts" paragraph itself: the offsets are added (the column
  offset only on line 0), and a `sourceURL` comment, found by scanning the
  source as JavaScript, replaces the name and takes the offsets off again. A
  `js_function` whose script (other than 0, which is no script) has no
  `js_script` before it, a second `js_script` for one script, a `js_script` of
  any count of words but five (a record of four, from a recorder that did not
  write the origin yet, is refused as the contract says), a length or flag 4
  that the blob does not bear out, and text that is not UTF-8 with a lone
  surrogate in its three-byte form are streams the reader refuses; a flag it
  does not know is shown as a record it does not understand.
- `GET /api/recording/steps` (`get_recording_steps`): the executed steps from
  `from_step` or `from_word` (default step 0), at `detail` `call`, `branch` or
  `instruction`, with `next` (a step and how many of its items were returned)
  to continue, or backward from `before_step` and `before_skip`; every page says
  in `previous` where the one before it ends, null at the start of the stream.
  `call` pages hold calls and the ways a frame left (`call`, `return`, `unwind`,
  `tail_call`), `branch` pages those and every decision, `instruction` pages
  every instruction with its decision and no call items. A call, return, unwind
  or tail call has the step of the instruction that runs next, and `offset` is
  the instruction that called or left: for a direct call or a return that one
  ran at `step` - 1, which is what the executions of a site say.
  `function_names` gives the JavaScript functions of the page their names, by
  `js:<function number>`.
  A start deep in a multi-gigabyte stream opens from the nearest checkpoint.
  `limit` is 1 to 1000 and `budget_ms` 1 to 10000 (default 2000); a page the
  budget cut short says `budget_exhausted` and `next` continues it.
- `GET /api/recording/site` (`get_recording_site_executions`): every execution
  of the instruction at one `offset` of one function (`kind`, `id`, `function`),
  in order after `after_step`, with the decision a branch took. The index
  says which stretches the function ran in; `exhausted` says every one was read,
  otherwise `next_after_step` continues.
- `GET /api/recording/dispatchers` (`get_recording_dispatchers`): without
  `offset`, the places that ran often and went on in many different ways, the
  likeliest interpreter dispatcher first (`limit` 1 to 20, default 5), each with
  its handlers and their counts. `form` is `call` (one call that entered many
  functions) or `branch` (a `br_table`, a `switch`, or tests that decide on one
  value together, joined from the stored bytecode). A `switch` is one place also
  where its labels are worked out when it runs, as `case name('0x1'):` in
  obfuscated code, and what such a label calls is no choice of the `switch`. It
  is a ranking and not a verdict: a tokenizer's `switch` has the same form, and
  so has the switch V8 puts at the start of a generator or async function to
  resume it. All counts are of one moment of the index. `budget_ms` ends the look
  over the candidate functions, the busiest first (`budget_exhausted`,
  `examined_functions` of `candidate_functions`); `complete` says all were looked
  at, every `switch` was read as one place and the counts are the whole stream's,
  and `index.error` names the first place a damaged stream cannot be read, as a
  sequence read over it does with 422. With `kind`, `id`,
  `function` and `offset` of one of them, what it chose each time, in order
  (`limit` 1 to 1000), with the stack depth; `next_cursor` goes back as `cursor`
  until `exhausted`, and `after_step` begins at a step instead. While the
  recording is still being written, a sequence and the executions of a site end
  where its last word settles what ran: a call whose entry has not arrived is
  left out, not shown as null, and `after_step` reads on from there. What a place
  chooses between is read from what ran so far (a branch that goes on to a call
  is one choice with it only once that call has entered three functions), so it
  can change while the index grows: a `cursor` names the reading of its pages,
  and one that no longer holds is refused with 409 rather than joined with pages
  that name handlers another way. A call counts once each time it runs, by the
  first function it enters, not by what a built-in calls back later; the target
  of a Wasm tail call belongs to the `return_call` and not to the call below. A
  handler is
  `js:<function number>`, `wasm:<module>:<function index>` or `at:<offset>` in
  the dispatcher's own function, and null when the call entered no function the
  stream records (one of V8's own or a host function). What it cannot tell: two
  bytecode numbers that run one handler are one handler, a handler made of
  several steps is one handler, a Wasm `br_if` ladder is not joined, an `if`
  ladder that reads its value again after a call, from an object or from an outer
  variable that the program assigns, is not joined either, since the call can
  have changed it, and handlers that each choose the next from a call of their
  own have no one dispatcher, so such a program shows as several places with a
  part each.
  A JavaScript function has no function index: its rows leave `function` out,
  a request may too, and `function=0` is accepted and ignored. Each ranked row
  carries `sequence_call` and, for JavaScript, `source_call`, the tool and
  arguments of the next call as they are accepted. An `offset` at which nothing
  chose is answered 404 with the offsets that do.

  A JavaScript dispatcher and each of its handler functions have
  `source_range`: `sha256` of the whole script, the `artifact_id` of the stored
  artifact with that digest (null when the session holds none), `start_byte`
  and `end_byte` in those bytes (V8's range, which starts at the parameter
  list), `name` with `name_from`, and `written_at`. The name and place are read
  from the parsed source only: the function's own name, or the property,
  variable or member it is written as; an element of an array literal or a
  property of an object literal gives `written_at`. A computed key gives
  nothing. `handler_keys` says what is known of the key behind each handler.
  For a `br_table` or a `switch` the recording holds the index, so a place
  handler has `selected_by` (`br_table_index`, `switch_case` values or
  `generator_resume_point`, and `default`, which a value that is no small integer
  is too: V8 tests for one before its table, and those tests are part of the
  choice). For a test ladder or a call through
  an array, object or Wasm table it does not: the recording holds which function
  ran, not the key it was read with, and `written_at` is where the source puts
  the function, which a program may have changed since.

  A place in a JavaScript function has `source_position` instead: where the
  statement stands that the code goes on with. V8 sends every value that no case
  of a `switch` takes to a jump of its own right before the first case's body.
  Such a place has the position the jump leads to: the body of `default`, or
  what follows the switch when there is none (the next statement, or the loop
  that goes round). So two places can have one position, as a `default` that
  shares its body with a case. A place whose code has no position in the
  bytecode, as an arm of `x === 1 ? 5 : 6`, has `source_unavailable` and no
  position; it is never given a neighbour's.

  A sequence says `total_choices`, the choices of the whole stream that reached
  a handler as the index counts them (a call that entered no recorded function
  is a null choice and is not counted), and `returned`; a page that does not
  reach the end also says `more`, and `budget_exhausted` when `budget_ms` ended
  it rather than `limit`. `format=compact` gives the same page as
  columns (`handlers`, `choices` as indexes into it with -1 for null,
  `step_deltas` with the first step first, and one `depth` or one per choice),
  with `limit` 1 to 10000 (default 1000).

  While the index does not cover the stream, a ranking or a page has a top-level
  `incomplete` sentence, which says how far it is, and so have the function
  counts, the executions of a site and a source read. A ranking also has it, with
  `complete` false, when the way from one test of a `switch` to the next could
  not be read from the bytecode, as with `case yield 1:` inside a `try` that has
  a `finally`. Such a `switch` is listed in parts: `incomplete` names its
  function and where they stand, and the row and the sequence of each part have
  an `incomplete` of their own. A function or event the
  stream does not hold yet can still come while the index or the recording
  grows, so naming one is not a 404: the answer has nothing in its place
  (counts of 0, no `hits` with `exhausted` false and `next_after_step` null, a
  null `form`, no `functions`, a null `located`) and `incomplete` says which of
  the two is behind. `wait_ms` (0 to 60000, default 0), on these five and on
  `list_recording_streams`, waits on the server for the index to cover
  every word the stream holds, and `index.wait` says whether it did
  (`timed_out`) and how long that took; at most eight reads wait at once, the
  event waits included (503 beyond), and one whose index is there takes no slot.
  `list_recording_streams` has `index` with the percentage over all streams, a
  verdict that is pending on the decoder says how many words it has read, and
  `recording.verdict_rests_on` names the checks behind the verdict: conditions
  1 to 5, where [`get_session_completeness`](#session-completeness) rests on the
  verifier's 1 to 4 and says so in `recording.verdict_rests_on`.
- `GET /api/recording/source` (`get_recording_function_source`): captured
  content, listed by MCP only with `--allow-content`. The source text of the
  JavaScript function `kind=js&id=`, or with `offset=` of every function the
  dispatcher at that offset of it chose, ordered by number, the dispatcher
  itself (`role` `dispatcher`) included when some handlers are `at:` places
  inside it. A page holds at most `limit` bytes of text as JSON writes them
  (1024 to 98304, default 65536); a function longer than that goes on, and
  `next_cursor` is null at the end. The ranges are in the dispatcher answers at
  every level. A Wasm function has no source text (400), and `not_javascript`
  says how many handlers of a dispatcher are such functions.
- `GET /api/recording/values` (`get_recording_values`): captured content, listed
  by MCP only with `--allow-content`. What a replay read at the places its
  [recipe](../docs/product/replay-tool-v1.md#values) names, so `replay=` is
  required here. It reads the replay's `values.jsonl` in the form
  [`reb-replayed-values-v1`](../docs/product/replay-tool-v1.md#the-lines), and
  no other: 409 for one that an earlier `replay-recording.py` wrote, which has
  to be played again. `sites` lists the places as the first line of that file
  does: `names` says what each value of a row is, `offset` where the replay
  stopped for it, `states` how often, and `problem` why not. A row is one pause:
  its `site`, its number among all states (`state`), the `values`, whether all
  before it `agreed` with the recording, and the `step` of the replay's stream
  that was about to run, with its `word` and `bits`, so `get_recording_steps`
  with the same `replay` goes on from there. The choice a dispatcher then makes
  has a later `step` in `get_recording_dispatchers`: the one it led to. A value
  is the JSON the replay wrote: every object in it is a description, whose `is`
  says of what, such as `{"is": "undefined"}`. The keys of an object come
  sorted. The order in which the page sees its properties is in the file.
  `site=` keeps one place, `from_word=` starts at a word, and pages of `limit`
  rows (1 to 1000, default 100) follow `next_cursor` to null. A page also ends
  at 1 MiB, and when `budget_ms` is used up. `cut` says why rows are missing at
  the end, where some are, and `total_rows` counts those that are there. `step`
  is null, and counted in `rows_without_step`, for a row past what the index
  covers and for one at whose place no step was found. The rows of a place that
  follows its dispatcher (`follow`) are in `states.bin` and not here. 404 for a
  replay without values.
- `GET /api/recording/locate` (`locate_recording_event`): the step, word and
  frames at which the stream holds a copy of the event with `process_id` and
  `sequence`. A Wasm frame whose function has returned to the embedder is not
  shown, and neither is the stand-in of a tail-called host function; a
  JavaScript frame shows as the last entry words leave it, because the stream
  records no JavaScript return. A Wasm stack set aside by a JSPI suspend is not
  on the stack of the event until its `wasm_resume`.

Errors: 400 for a parameter that is missing, repeated, unknown or out of range;
404 for a session without a recording, a stream not in it, or a function, site
or event that a finished stream does not show; 409 for a dispatcher `cursor` whose reading the
grown index no longer holds; 422 for a stream the reader cannot decode (the
message names the reason, word and bit); 500 when the recording or the index
cannot be read. A definition table is bounded at 256 MiB of
heap (limit 422 `resource_limit`), because a stream can name up to 2^24
definitions of a kind and the index stores about the size of a
definition-heavy stream (1.03 times, measured, 4 imports per instance, at the
default checkpoint cadence of 65,536 words); the answer names the
table and the limit. `capture clear` removes the recording first (with its own
checks: it refuses, removing nothing, while the recorder holds the folder) and
`recording-index/` and the replays of it (`recording-replays/`) right after it,
before the events and every other step, so that no later failure leaves them
behind; a clear that cannot remove one answers 500 and finishes when repeated.
An evidence package never contains any of them.

## Guest VM states

Nine operations read what a guest VM held at every step of a replay, and start the
replay that keeps it. [The design](../docs/product/vm-states-v1.md) says how the VM
and its registers are found, and [the file format](vm-states-v1.md) what is read.
Every value is captured content, so through `reb-api mcp` all nine are listed only
with `--allow-content`; `vm_state_action` needs `--allow-effects` as well.

- `GET /api/recording/states` (`get_vm_states`): the replays that hold states, each
  with its `sites` (a followed dispatcher each, with the verdict of the job's short
  look) and what the search that made it came to (`search`: its `outcome`, `error`,
  `threads` and `not_looked_at`, or null when that is not known), the `job`, and
  `tools`, which says whether a job can be started here and what is missing. `wait_ms`
  (0 to 60000) waits for a running job to end; at most eight reads wait at once, the
  event waits included.
- `POST /api/recording/states/actions` (`vm_state_action`): `start` with
  `confirm_offline_execution: true` plays the recording again, offline, and answers
  at once with the job. Without the confirmation it is 400 and nothing is read. 409
  `state_conflict` when the session still records or has no recording to replay, when
  a job runs, here or in another backend on the same session, or when the replay
  program is not here. `stream` names a thread, `dispatcher` one place of
  `get_recording_dispatchers` (with its `stream` when the recording has more than one,
  since the ID of a place belongs to one thread), and `most_steps` ends the states of
  each VM after so many steps; the default is every step. `stop` ends the job and the
  program it started.
- `GET /api/recording/states/machine` (`get_vm_machine`): the verdict, `roles` and
  `operations`.
- `GET /api/recording/states/program` (`get_vm_program`): the program as it ran.
- `GET /api/recording/states/steps` (`get_vm_steps`): the run, filtered by
  `operation`, `at` (a place in the program) or `writes` (a cell).
- `GET /api/recording/states/at` (`get_vm_state`): everything that has a role, at
  one step, with what changed since another.
- `GET /api/recording/states/value` (`get_vm_value`): one value in full, in pages.
- `GET /api/recording/states/trace` (`trace_vm_value`): what a value was made of, or
  what used it.
- `GET /api/recording/states/pictures` (`get_vm_pictures`): how values behave over
  many steps, in as many numbers as a picture has columns.

The seven reads of one VM take `replay` (from `get_vm_states`) and `site` (default
0), and `position`, `program` and `operation_offset`, which name another value for
these roles, or another distance between the position and the operation, when the
search was wrong. They change that answer only. When two distances fit nearly as well,
`get_vm_machine` gives the second as `other_offset`.

Read `note` of `get_vm_machine` before its roles. It says what could not be told apart
and what the search left out for its size, with how many there were. `verdict` `none`
means that this search found no VM, which is no proof that there is none. A machine of
which hardly an instruction is understood is never `strong`.

An interpreter that ran several programs has one row for each in `codes` of
`get_vm_machine`. A place in a program means something only with its `code`, so
`get_vm_program`, and `get_vm_steps` with `at`, take one (default 0), and each row
says which it is of. A program that is decrypted where it stands, once or each time it
runs, is one program.

`does` says what an instruction did, and `understood` whether that is certain:

- the rule was computed at the step that is shown and gave what the instruction left, and
  chance would hardly have found one that fits as often (`checks` runs);
- no other rule that such an instruction can have fits all of its runs as well and says
  something else, but for a sum that is cut to 32 bits, which shows only once one was more;
- a jump went where its condition says;
- nothing else changed, and nothing was taken off the stack that `does` leaves out;
- no `other_offset` names a second place where the operation can stand.

Otherwise the words say `maybe`, name both rules when two fit, or say only what changed. A
jump that was taken each time and can have a condition all the same `goes to 36, as each
time it ran`. `jumped` is null when nothing tells whether the instruction jumped.

`interpreter_changes` counts what changed and is taken for the interpreter's own: its
position, a copy of what the instruction worked with, and an instruction it decrypts where
it stands. In WebAssembly, a local or global that nobody knows the use of is named in
`wrote` when what it got is no such copy.

A stack is listed from its bottom, `top` is its last item, and of a long list
`items_left` counts what is not shown. A slot of eight bytes in WebAssembly is shown the
way the rules of the machine take it: as a whole number, as a number with its kind, or as
a floating one. When no rule tells, it is its sixteen digits after `0x`.

`call` of `get_vm_state` is the call of the guest's own that the step is in. A register
of another call is another value, so `set_by`, `next_change` and `trace_vm_value` stay
inside it. A trace that had to stop has `unfinished`. `steps_unread` counts the steps on the
way whose instruction is not understood, so that it can have read the value too, and
`first_unread` is the first of them.

A job ends with one `outcome`. `followed` has a VM and every step of it (or as many as
`most_steps` asked for). `no_machine` and `no_dispatcher` are said only when every thread
was searched and its replay ran as the recording did. When none was found and a thread
could not be searched, or its replay left the recording, the job is `failed`, since a VM
can still be there: `error` names each such thread with its reason, and `threads` lists
all. `not_reached` means that no state could be kept at the `dispatcher` that was named,
mostly as the replay never came to it. `failed` and `stopped` keep the short look when it
had found a VM, so `replay` and `site` can be there as well; `most_steps` of that site
says that these are its first steps only. `error` can hold what the replay program
printed while it ran the captured code, so it is captured content too.

A search that found a VM takes the place of older ones: the replays that such jobs made
for the same places of the same thread, with no more steps of any, are removed. A read of
one of their numbers is 404 and names the replay that took its place. A replay that a
person made with `tools/replay-recording.py` is never removed. All of them go with the
session's folder.

A *step* is one instruction of the guest VM, from 0. A *cell* is one thing that can
change: `12` is what stands at place 12, `12.length` the length of its list, `12[7]`
an item, and `12@4096` the four bytes at address 4096 of a memory. Places are
numbered in the order the replay met them, so an ID holds for one site of one replay.
Every answer has `replay`, with the verdict of that replay: nothing in it was
captured from the page.

The first read of a machine reads the whole file and works out its roles; the four
machines read last stay in memory. Reads that ask for the same machine at once share
one search, which ends when the last of them has gone. A file that does not hold what
the format says is 422 with the byte it fails at. Only a replay with a verdict is read; a job removes what
a replay without one leaves. `whole` is false when the file has no end record: the steps
it has are read, and `left_out` is not known.

## Cross-references

`get_xrefs` (`GET /api/xrefs`) lists, for one selection, the evidence that points
at it and the evidence it points at. It is read-only and does not change any
store. `kind` is `request`, `api` (a fingerprint API call or property read),
`artifact` (optionally narrowed to a Wasm function or import with `byte_offset`)
or `vm_handler`; malformed values return 400. A selection the store no longer
holds, or whose identity is ambiguous, returns 200 with `selection.status`
`unavailable` and a `reason` instead of rows. A `vm_handler` selection uses the
analysis already cached in this backend and reports `analysis-not-ready` rather
than computing one.

Rows are links the stores already hold: the recorded parent event, the renderer
request named as a request's initiator (for a memory-cache reuse, the request
whose response Blink reused, as `reused_response`, never as an initiator, and
only when it has the reuse's host and started before it, as the request index
decides; otherwise the gap `reused-source-not-this-load` says which), its
lifecycle events and captured
response, the host events whose exact parent is a retained dispatch sample of the
selection, the artifact's creator event, parent and children, and Wasm import,
export and direct-call uses. A link that was not recorded is listed under `gaps`
with its reason. No caller is ever inferred, and this route does not replace
`get_vm_host_links`.

Totals cover the whole store up to `snapshot`; rows are one window at a time,
oldest first, so a selection with hundreds of thousands of links costs the same
memory as a small one. Pass `direction`, `offset`, `limit` and the first
response's `snapshot` to page within one list; each list has its own
`next_offset`, null at its last row. The first page of a selection reads the
whole store for its totals. Until another selection is read, its later pages
start near their first row and stop at their last, in one read for both
directions. Without `snapshot`, a page is counted again when the store grew, or
when something else the list was made from changed: the artifact manifest for
`api` and `artifact`, the loaded VM analysis for `vm_handler`. So a selection
that was `unavailable` is found by the next call once its artifact or its
analysis is there. With `snapshot`, a list keeps to what it was on its first
page. A store scan that exceeds its
30-second deadline sets `coverage.status` to `partial` with `scan-deadline`, and
counts cover only what was read; a later page the deadline cut short says the
same and can lack rows its totals count. A malformed record is counted and
skipped. The
`filter` is a case-insensitive substring over the names on the rows and never
reads captured source bodies.

## Flow graph

`get_flow_graph` (`GET /api/flow-graph?session_id=[&generation=&cursor=&limit=]`)
folds every recorded stack of one session (request, navigation, async
scheduling and walked cookie-write stacks) into one observed graph: realms as
contexts, JavaScript, eval and Wasm functions and request, navigation and
cookie-write sinks as nodes, and call, await, task and omitted edges that name
the frame, language and eval boundaries they cross. The fold reads every
record, with no stack, node, edge or path budget and no deadline that cuts it.
It is kept per session in memory (the four sessions asked for most recently)
and only moves forward, so a request reads only the records appended since the
last. A request folds for at most 10 seconds and then answers what it has with
`coverage.caught_up` false; the next request goes on from there. `complete` is
true once every record and artifact the stores held is folded. A frame that
does not resolve keeps its script ID and a reason; a lost scheduling stack is
a `chain_cut`, never a bridged edge.

The answer is paged by node, so no answer has to hold a whole large session:

- Every page carries the head (`coverage`, `stacks`, `not_shown`,
  `node_count`, `edge_count`), every context and `analyst_names`. Nodes are
  grouped by context, so a context's nodes are the IDs from its `first_node`
  on.
- `nodes` holds the IDs from `cursor` on: at least one, and as many more as
  keep the page within `limit` nodes and edges (default 65,536). Each edge
  comes on the page that holds its later end, so a client that reads from
  cursor 0 along `next_cursor` has both ends of every edge it reads.
- `generation` names the graph's node and edge IDs and is never reused, even
  across restarts. A request without it folds first. A request with it folds
  nothing and answers a page of that graph, so the pages of one generation
  stay one graph while the stores grow; once the graph has moved on it answers
  409, and the client asks again without one.

Each node carries `stacks`, the distinct stacks through it. An edge with no
crossing omits `crosses`, and one whose sites resolve to no position omits
`sites`. A cursor past the last node returns 400.

The stacks themselves are not in the graph answer, because a large session
holds far more of them than any page should carry.
`get_flow_graph_paths` (`GET /api/flow-graph/paths?session_id=[&generation=]`,
`flow-graph-paths-v1`) serves them on demand. It takes exactly one selector:
`node`, the stacks that walk it; `process_id` and `request_id`, the stacks one
renderer request's `request_initiator_stack` record named, as its
`request_initiated` record carries them; or `digest`, 64 lowercase hex
characters, optionally narrowed by `process_id`. `nodes` and `edges` list
every node and edge any matching stack walks, so one answer lights them all.
`paths` is one page of the matching stacks in the order the session first
recorded them: `cursor` and `next_cursor`, and `limit` (default 64, clamped to
1 to 1,024). Each path carries its own nodes and edges, its occurrences,
whether its frames were retained and the number of requests it started. Pass
the generation the node IDs came from: the route never folds a session
further, so it answers 409 once that graph has moved on. A session not folded
yet is folded first. No selector, more than one, `request_id` without
`process_id` or a node the graph does not have returns 400.

Both routes are read-only. A client that disconnects stops the fold where it
is, and two requests for one session share one fold. Folding rules, the answer
and the bounds that remain are in [flow-graph-v2.md](flow-graph-v2.md). The
`reb://` stored-evidence workspace forwards both to the bundled backend.

## Graph layout

`post_graph_layout` (`POST /api/graph-layout`) lays out caller-supplied graphs
for the Flow graph and the Sources Graph view with Triskel, a control flow
graph layout engine built on SESE regions and Sugiyama layering, vendored at
commit `196ba112eba992c1460af3097c038defcf7a7e45` and built with one upstream
defect fixed
([vendor/README.md](../apps/origin-trace-backend/vendor/README.md#fixed-at-build-time)).
It reads no evidence and writes nothing; it is pure computation over the body.

```json
{"graphs": [{"nodes": [[120, 40], [80, 30]], "edges": [[0, 1], [1, 0]]}]}
```

`nodes[i]` is node `i`'s width and height, each a finite number above 0 and at
most 100000; `edges` are `[from, to]` node indexes, self loops, duplicates and
cycles included. The response keeps request order:

```json
{"schema": "graph-layout-v1",
 "engine": {"name": "triskel", "revision": "196ba112eba992c1460af3097c038defcf7a7e45"},
 "graphs": [{"status": "laid_out", "nodes": [[0, 70], [20, 250]],
             "edges": [[60, 110, 60, 210, 60, 210, 60, 250],
                       [73.33, 280, 73.33, 410, 220, 410, 220, 380, 220, 380, 220, 250,
                        220, 250, 220, 210, 220, 210, 220, 70, 220, 70, 220, 30,
                        220, 30, 220, 0, 80, 0, 80, 70]],
             "width": 220, "height": 410, "elapsed_ms": 0}],
 "elapsed_ms": 4}
```

The back edge `1 -> 0` leaves node 1's bottom, runs around the right side and
enters node 0 from above, so the drawing's top is that waypoint at `y` 0 and
node 0 starts at `y` 70.

A laid-out graph gives each node's top-left corner and, for each input edge,
Triskel's waypoints as a flat `x0, y0, x1, y1, ...` list from the source to the
target. Values are rounded to 2 decimals and moved so the drawing, waypoints
included, starts at `0, 0`; `width` and `height` are its extent. Separate
weakly connected parts are laid out one at a time and packed in rows, largest
first. Any other graph has `status` `failed` and a `reason`.

The route lays out any number of graphs of any size, with no request deadline.
Triskel's cost grows faster than the node count, so the caller decides what to
send. Measured on structured control flow graphs: 2,000 nodes about 1.5 s,
4,000 about 3 s, 8,000 about 10 s, 16,000 about a minute and 32,000 about 4
minutes, with at most 68 MiB of worker memory. On tree-like graphs with some
back edges it is about the square of the node count: 1,000 nodes 0.6 s, 3,000
nodes 6.6 s, 8,000 nodes 85 s. The UI sends a graph of up to 2,000 nodes and
8,000 edges unasked and a larger one when the researcher asks.

- A body is at most 64 MiB, about 5 million nodes and edges at the 13 bytes
  each a block graph takes. The largest block graph measured, a 7.4 MB
  function near the engine's body limit, is 1.15 million (14.6 MiB). At
  Triskel's measured growth a graph near the bound would run for years, so a
  larger body is refused at once rather than started. Malformed JSON, an
  unknown member, a bad size or an index outside its graph returns 400 with an
  `error` and lays out nothing.
- A client that closes the connection drops the request, which stops its
  worker. That is the only way a layout stops before it ends: a graph has no
  time budget, so a slow or loaded machine costs no graph its layout. The UI's
  **Cancel** and leaving the view close it.

Triskel is third-party C++ fed graphs shaped by captured pages, and this
revision can crash on some inputs, so it never runs in the server. Each request starts the backend executable again as a contained
`--graph-layout-worker` process with no network access (on macOS no file
access either), a 2 GiB resident memory limit and no core dump, so a crash
ends it at once and leaves no image of the graphs; at most two run at once and
later requests wait for a slot. A graph that crashes the worker or reaches the
memory limit is `failed`, and a new worker continues with the graphs after it.
Upstream Triskel never finishes layer assignment on some graphs; the backend
compiles it with that loop ended, so such a graph is `failed` at once with a
reason that says so
([vendored sources](../apps/origin-trace-backend/vendor/README.md#fixed-at-build-time)).
A layout with
overlapping nodes or an edge that does not reach its nodes is `failed`, so a
`laid_out` result never has either. The worker adds a virtual root and, where a
part has no node without out-edges, a virtual exit, both of size 0, which
Triskel needs; neither appears in the result.

The MCP projection lists it only with `--allow-effects`, like the contained
JavaScript formatter, since it launches a worker process. The `reb://`
stored-evidence workspace forwards it to the bundled backend.

## Artifact text pages and search

`GET /api/artifacts/{artifact_id}/text` (`get_artifact_text`) returns one
verified page of any retained artifact as `reb-artifact-text-v1`: `text` in
`encoding` `utf-8` (default), `hex` or `base64`, from `offset` (default 0) for
up to `length` source bytes. A page covers at most 65,536 bytes for UTF-8,
32,768 for hex and 49,152 for base64, and stops earlier so `text` costs at
most 98,304 JSON bytes once escapes are counted, so the whole document always
fits the 128 KiB MCP inline limit. `next_offset` continues and is null at the
end; `complete` says one page held the artifact. A UTF-8 page that starts
inside a character begins at the next one (`offset` is where it began), a
character cut by `length` is finished from the next bytes, and invalid bytes
become U+FFFD, counted in `replacements`. Compiled script text keeps each lone
surrogate as its own three-byte sequence (`ED A0 80` through `ED BF BF`), as V8
writes it, so the text is not valid UTF-8 and its digest covers exactly those
bytes. A page shows each such sequence as one U+FFFD, counts it in
`lone_surrogates` apart from `replacements`, and adds `lone_surrogates_note`
saying the replacement is display only; the stored bytes do not change. Each
page re-verifies the artifact's
SHA-256, as `get_artifact_content` does. Header blocks and cookie lists
(`request_headers`, `response_headers`, `cookie_list`) are refused with 400
unless the read passes `credential_values=1`, because they hold `Cookie`,
`Set-Cookie`, `Authorization` and cookie values; `get_request_headers` and
`get_request_cookies` read them with those values withheld unless they get the
same parameter. `reb-api mcp` never lets a model pass it and passes it only
with `--allow-content` (`x-reb-mcp.credential_values`). Without it the other
header values are [withheld](#withheld-content) too.

`GET /api/artifacts/search` (`search_artifact_text`,
`reb-artifact-search-v2`) finds `q` on one line in every selected artifact, as
Sources Search does: literal text, or with `regex=true` a regular expression
in the Rust `regex` syntax. That engine's matching time is linear in the text
whatever the pattern, so captured text cannot make a search backtrack; `^`
and `$` match at line breaks and an empty match is not counted. Without
`match_case` (default false), letters fold by Unicode simple case folding, as
Find in Sources folds them. Header blocks and cookie lists are searched only
with `credential_values=1`.
`kind`, `artifact_id`, `session_id`, `navigation_id`, `frame_id`,
`execution_context_id`, `sha256` and `host` select artifacts as
[`get_artifacts` filters](#filtered-and-paged-reads) do, oldest first.

Every selected artifact is read whole, whatever its size, verified against its
manifest digest and searched on every core; nothing is skipped for size and
there is no deadline. A request that goes away stops the search with 499.
`total_matches` counts every match exactly, `matches` is one page of them
from `offset` (`limit` 1 to 200, default 50) and `next_offset` continues.
Each match names its artifact, `byte_offset` and `byte_length`, 1-based
`line`, `column` (in characters) and `utf16_column` (in UTF-16 code units, as
the editor counts), `utf16_length`, the match (its first 256 bytes when
`match_complete` is false), and up to 48 bytes of the same line in `before`
and `after`, with `clipped_before` and `clipped_after` saying whether the line
continues. `files` gives each artifact on the page its exact match count and
the offset of its first match. `coverage` names artifacts that could not be
read or verified (`complete` is false then) and those whose bytes are not
valid UTF-8. A search matches a lone surrogate as the U+FFFD it is shown as,
which keeps every byte and UTF-16 offset, and each file in `files` gives its
`lone_surrogates`; `coverage.with_lone_surrogates` lists those artifacts and
`coverage.lone_surrogates_note` says the replacement is display only. The count is kept per query and artifact set (eight searches), so
a later page reads only the files whose matches it lists. v1 skipped files over
16 MiB, read at most 64 MiB per call, stopped after 10 seconds and took at most
100 matches from a file; v2 has none of those limits.

In a WebSocket message log (`websocket_messages`,
[native WebSocket v1](native-websocket-v1.md)) each message, and each close
reason or failure, is searched on its own, without the heads between them, and
`line` and `column` count from its start. The match's `websocket` names the
connection (`process_id`, `request_id`) and the message (`direction`, `number`,
`offset`) for `get_websocket_message`. A message cut between two segments of a log
is searched in its parts; `q` of `get_websocket_messages` searches it whole.

`inspect_wasm` returns one window of a module of any size: `row_offset` (or
`byte_offset`, which starts at the row for an original byte) and `row_limit`
(1 to 2048, default 2048). The window also stops at 98,304 bytes of serialized
rows, and `row_window` gives `offset`, `rows`, `total_rows` and `next_offset`.
`search_wasm_inspection` (`GET /api/wasm/search`) finds a case-insensitive
literal `q` in the text of every row, counts every match and pages them with
`match_offset` and `match_limit` (1 to 1000). Both decode with no deadline; a
request that goes away is answered 499. See
[WASM Inspection v2](wasm-inspection-v2.md).

The two artifact text operations and `search_wasm_inspection` return captured
content and change nothing. MCP lists them only with `--allow-content`, as described in
[permission levels and content reads](#permission-levels-and-content-reads).

## Artifact map

`GET /api/artifact-map?artifact_id=<id>` (`get_artifact_map`) returns a fixed-size
entropy and kind summary of one captured artifact. It reads the blob
incrementally and verifies its hash in that read, so the response stays near
46 KB for an artifact of any size. The [artifact map contract](artifact-map-v1.md)
states the 256-byte minimum window, the 7.0 bits per byte threshold, the kind
sources and the error statuses.

## VM analysis runs

`GET /api/analysis/vm`, `/api/analysis/vm/opcodes` and
`/api/analysis/vm/host-links` answer from one analysis of the artifact manifest,
the event store and the capture provenance as they are at the time of the call.
A worker of the backend runs it, one run for one state of those files and one
run at a time: a call whose state is published gets it at once, one whose state
is being analyzed joins that run, and any other gets the next run. The worker
takes none of the readers other reads share. It finishes and publishes a run
whose callers all left, because a client that gave up asks again. A run goes on
from the records the last one read, so an appended record costs that record and
not the store; a store that was replaced, cleared or changed in place is read
from its start.

`wait_ms` (0 to 60000, default 20000) is how long a call waits for its run;
`reb-api mcp` passes 10,000. When it runs out:

- The last analysis published answers with `store_changed: true`, so a session
  that grows faster than it is analyzed still has an answer. It holds every
  record stored before `analyzed_up_to_ms` (Unix milliseconds). The run goes on:
  send the request again for the newer one. A client that needs all that was
  stored at some time repeats it until that time is reached or the mark is gone.
  Both fields are outside the document digest.
- While the first analysis runs there is none, and the answer is 202 with
  `status: running` and `progress`: the part that runs now (`phase` of `phases`),
  `done` of `total` in `unit`, and `elapsed_ms`. It holds nothing of the analysis,
  so never read it as a session without findings; send the same request again.

These waits do not count against the eight waiting reads.
`POST /api/analysis/vm/experiments` needs the opcode workspace of the session as
it is and answers 503, with nothing run, when that is not done within 20 seconds.

The opcode workspace and the host links name the digest of the document they were
derived from. To join them with an analysis just read while the session grows,
pass its `document_digest` as `analysis_digest`: while that analysis is the
published one, it answers instead of a new run. Otherwise the current analysis
does, so compare the digests. `offset` and `limit` page `results` of
`/api/analysis/vm`, with the total and `next_offset` in `page`.

A run writes the documents to `analysis/` in the artifact store, for other
programs that read them. Where the store is read-only, as a session opened from a
folder nobody can write, they are kept in memory until the backend stops, its log
says so, and every read, the artifact map's included, answers from them.

A run folds each record into what the documents need of it and lets the record
go. What it keeps grows with the distinct sites, modules, functions and opcodes
of the session, its requests and its sampled guest dispatches; of any other
record it keeps a bit or two that say it was read.

## Exact native Traffic to VM selection

`GET /api/analysis/vm` without selectors remains session analysis. It lists
every analyzed artifact. The backend spools each result to an unnamed private
file in the artifact store, or in the system's temporary folder when the store is
read-only, as it is produced and streams the published canonical
bytes, so memory holds the document's other fields and a byte range per result,
however long the session. `view=findings` lists only failed results and those
with a candidate or likely-vm tier, and `results_view` counts the tier-none
results it leaves out. Every failure is listed, so the session view is streamed
from the spool like the whole document. VM Lab reads this view and counts the
failures by error code in its notice, because a failure is never a finding.
The view combines with a request
selection, and both are in the ETag. A request
selection must supply all four nonzero canonical fields: `request_id`,
`session_id`, `root_process_id` (32-bit), and `root_sequence_number` (64-bit).
Incomplete, malformed, or repeated selectors return 400. The selector and ETag
include the complete native root, never just a reused numeric request ID.

Selected results require `exact_request_links`: a unique native
`request_started` root, a same-process/session `response_started`, and a retained
successful `artifact_captured` event whose `parent_event_id` equals the
manifest's `creator_event_id`. Request/frame/navigation metadata must agree;
root and response browser-context tokens must agree. The response sequence is
producer-owned, not a URL, timing, same-frame, or content-hash match. Identical
redelivery is idempotent, conflicting identities and multiple roots/captures
remain unlinked, and arrival order is not interpreted as causal order. Network
artifacts have no JavaScript execution-context or trustworthy document-generation
identity; neither is inferred. The exact request and creator event instances
bound this narrower body-capture relation.

The response labels selection semantics `exact-captured-response-body` and keeps
the evidence references. This proves that the analyzed bytes were captured from
that native response, not that the source ran, dispatched a guest VM, or caused
an outgoing request. Native redirects are one chain-level request, not an exact
CDP redirect-hop claim. Mixed hypotheses, generated source, allocating-script
snapshots, missing ACK/creator records, and historical captures without the new
parent link are excluded from exact selection. `runtime_context` counts the
artifact's frame records and names the `get_events` filter that lists them; it
is correlated context for unfiltered analysis and is never an exact filter.

Host/method/time correlations and incomplete roots stay in Traffic with an
explanation. Use the VM workspace navigation explicitly for unfiltered session
analysis. A rebuilt, matched Brave is required to produce the new capture-parent
link.
