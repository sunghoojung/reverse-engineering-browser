# Request index v2

Status: implemented in the Rust backend (`apps/origin-trace-backend/src/request_index.rs`)
and Traffic (`apps/research-ui/traffic_index.js`). The bundled `reb://`
stored-evidence workspace answers it, and the filtered `get_events` reads of a
row, through the bundled backend
([`StoredEvidenceBackend.swift`](../apps/research-ui/macos/StoredEvidenceBackend.swift)).

## Why

The polling window (`GET /api/events`) keeps the newest 5,000 network events.
A request is four to seven records, so Traffic could show only the last 700 to
1,250 requests of a session, and its counts described that window. The index
keeps one summary per request for the whole session.

Version 1 held every row in memory and in one JSON file, so it stopped at
131,072 requests, 8 members and 8 response-body parents per row, 4,096 worker
tab sets of 256 tabs, 16,384 script identities, 65,536 `script_cookie` records
and 512 domain facets, and a session past them lost rows, counts and
resolutions. Version 2 keeps the rows in a database beside the store and has
none of those limits: memory stays bounded by the database's page cache
whatever the session's length, and every request of the session is a row.
Its answer is `format: "reb-request-index-v2"`; it drops
`index.unindexed_records`, `index.request_limit`, each row's
`members_limited` and `facets.domains_truncated`, which only described those
limits. The response-body counts of `get_session_summary` drop
`unindexed_records` for the same reason.

## Rows

The backend folds every network lifecycle record (`request_initiated` through
`request_failed`, and `memory_cache_reuse`, which is a whole row on its own)
and every `request_target` and `request_body` child of the event store, in
store order, into one row per request. Row identity, method,
path, status, type, time, tab and the target join follow `requestsFromEvents`
in `apps/research-ui/evidence_models_requests.js`; `make request-index-check`
replays one fixture through both and requires equal rows, sort orders, search
and filter matches, sizes and timelines.
Browser keys that correlate a loader with its renderer request are learned in
store order, so a key that only a later record establishes does not merge rows
already indexed.

Rows also carry what the lifecycle records hold beyond the row model:

| Field | Source |
| --- | --- |
| `transfer_size`, `resource_size` | The last terminal record's `encoded_data_length` and `decoded_body_length`; null when negative or absent. A request that failed or was interrupted after its response began ends with both zero whatever had arrived (a page that cancels it, for one), so then `transfer_size` is null, or 0 when the HTTP cache or a service worker answered, and `resource_size` the body length of its `response_body` record, or null without a record that counted one. A response Shields made keeps its zeros |
| `from_cache`, `from_service_worker` | `response_started` flags 2 and 4, or those flags on a renderer `request_completed` or `request_failed` ([requests answered in the renderer](native-network-v3.md#requests-answered-in-the-renderer)) |
| `shields` | `blocked` for a `request_failed` with payload `blocked_by_shields` and error -20, `replaced` for a `response_started` payload `synthetic_shields; mime`, else null ([what Shields did](native-network-v3.md#what-shields-did)) |
| `blocked_reason` | The reason of a version 3 `request_failed` with payload `blocked_before_network; REASON`, `other` for one this version does not know; of one that refused a [WebSocket](native-websocket-v1.md#the-records-of-one-connection), whose payload is the reason alone; else null ([requests blocked before the network](native-network-v3.md#requests-blocked-before-the-network)) |
| `unfollowed_redirect` | Where a redirect went that nothing followed, `{path, url_truncated}`; the row is then the request that got it, and `status` the redirect's own. `path` is null when the network service refused the redirect itself, and when a service worker answered with it. Null for every other row ([redirects that are not followed](native-network-v3.md#redirects-that-are-not-followed)) |
| `headers_lost` | The header blocks and cookie lists of the row that the capture did not keep, each `{part, reason}` ([missing final blocks](native-network-v3.md#missing-final-blocks)): a part in state 4 to 8 with that state, and a part that has no record although the request reached the network with `no_record`, or `download`. The index folds the `request_headers`, `response_headers` and `cookie_list` records it already passes, so a page of rows reads no record again. Empty while the request is open and in a session without request content |
| `memory_cache`, `static_data` | The row is a `memory_cache_reuse` record, and its static-data flag ([native network v3](native-network-v3.md#memory-cache-reuse)) |
| `race_network` | A renderer `request_completed` or `request_failed` with flag 4 (`from_service_worker`) on a row that also has browser records: a service worker race route. When the row has the worker's own answer ([what a service worker answers](native-network-v3.md#what-a-service-worker-answers)), that is the response the page received, and `mime_type`, `protocol` and `response_body` are its; without one (an older browser) the worker or the network may have answered, and the records do not say which. Its `failed`, `interrupted`, `status` and `error_code` are that completion's, what the page received, not the browser records' network attempt ([service worker ends](native-network-v3.md#service-worker-ends-without-a-response)) |
| `status` | As `requestsFromEvents`: the HTTP status, else `failed`, `incomplete` or `pending`; a request whose redirect was not followed has the redirect's status, whether or not it failed; a `memory_cache_reuse` row with no HTTP status (an MHTML archive resource, which carries none) is `finished`, because the load completed |
| `end_lost` | A `gap` with payload `service_worker_end_lost` names the row by `initiator_process_id` and `initiator_request_id`; a row with no response and no end then has status `incomplete` instead of `pending` |
| `response_body` | Why the row's response body is or is not retained, as `responseBodyCase` in `apps/research-ui/traffic_response.js` decides ([bodies the proxy never sees](native-network-v3.md#bodies-the-proxy-never-sees)): `case` is the state of the newest `response_body` record whose parent is the row's final `response_started`, which is a service worker's answer where the row has one and else the newest (or `malformed`, or `unobserved` for a body whose end the browser did not see), else why there is none; with a record, its artifact, lengths, partial index, `shared`, digest, sequence and time; and the final `response_started` (session, process, sequence), the creator of the row's script, Wasm or response body artifact. When that record names no bytes (a refusal or a malformed record), `earlier_snapshot` names the newest retained `partial` of the same response (artifact, lengths, partial index, digest, sequence, time), else null. The index keeps the newest record of each parent, and each one's newest retained snapshot |
| `preflight_for`, `preflights` | For a CORS preflight, a `request_started` of loader kind 11 ([CORS preflights](native-network-v3.md#cors-preflights)), the row whose `request_started` its `parent_event_id` names, or null when that row is not indexed; for every row, the preflights that name it. Each is `{id, method, path, status}` |
| `memory_cache_source` | For a version 2 `memory_cache_reuse` that names the request whose response Blink reused, that row's `id`, and `found` only when that row exists, was requested from the reuse's web host and started before the reuse; else `reason` is `not_recorded`, `host_differs` or `started_after` ([bodies the proxy never sees](native-network-v3.md#bodies-the-proxy-never-sees)). A found source adds its method, path, type, MIME type and `response_body` as above. Else null |
| `mime_type`, `protocol` | The final `response_started` payload (as for `response_body`), `mime; protocol=alpn` or `synthetic_shields; mime`: the MIME essence lowercased, and the ALPN token. Chromium writes `unknown` for a connection that negotiated none, such as plain HTTP; `protocol` is then null |
| `response_time_ns` | The first `response_started` record's time |
| `error_code` | The last non-zero `error_code` |
| `loader_observed` | Any lifecycle record other than `request_initiated` and `memory_cache_reuse` |
| `initiator` | `preflight` for a CORS preflight; else `worker` when `request_started` has flag 4; else `script_not_held` when its version 4 `request_initiator_stack` says that script asked for the request earlier and its stack was no longer held; else, for a `request_initiated` record or a non-zero `initiator_process_id` whose version 3 or 4 `request_initiator_stack` names a dedicated, shared or service worker (thread 2 to 4), `worker_loader` when no script was on that worker's stack, `worker_unwalked` when the renderer's 32 worker stack tables were in use (state 6), else `worker_script`; else `script` when its `request_initiator_stack` has the frames of a script that ran or had asked for the request earlier; when it has none, `parser`, `style` or `module_import` as a version 4 record says, else `not_known`, as for every record of an earlier version; else, without such a record, `renderer` ([native network v3](native-network-v3.md#request-initiator-stacks)); else `script` for a navigation with a `navigation_initiator_link`; else `browser` for a versioned browser record, else null |
| `initiator_frame` | The innermost frame of that walked stack resolved alone through its `script_identity` and retained source, as `get_request_stack` resolves frames: URL, line, column and function name, or a reason. The handler reads the scripts of new frames for at most one second per answer, from the whole artifact manifest, and keeps settled outcomes, so a later source artifact shows once the index next changes. A row whose script it did not reach has the reason `not_resolved_yet`; such an answer has no `ETag`, and asking again resolves more. Null without a walked stack |
| `tab_ids`, `tab_link` | The row's own `tab_id` plus the tabs of the set its newest `request_tab_link` names, from the `tab_set` parts indexed so far, and that link's kind, tab count and whether every part arrived ([native network v3](native-network-v3.md#request-owners-and-tabs)) |
| `extension_id` | The extension its `request_extension_link` names, else null |
| `watch` | The row's first `request_watch_match` ([native debugger observation v1](native-debugger-observation-v1.md)): its `session_id`, `process_id`, `sequence_number` and `frame_id`, and the `rule` slot and `method_matched` the debugger decoder reads, both null for a record the core refuses; else null. The renderer records at most one match per request, for the first rule that matches; a row holding more (a replayed or merged store) names its first |
| `tab_reason` | For a row with no tab and no extension, why it has no owner: the reason `get_session_summary` gives ([unresolved requests](native-network-v3.md#unresolved-requests)) from the row's renderer and browser start records; else null. A `memory_cache_reuse` is a renderer start for it |
| `main_frame` | `request_started` with resource type 0 that did not leave its tab on the page it was on: not status 204 or 205, which answer without a page; not stopped (error -3) before any response or at a redirect; not a download, so not loader kind 2 (`download`), not a CORS preflight (kind 11), which has its request's resource type, and no response with a MIME type Chromium saves to disk instead of showing (`saved_type` in `request_index/view.rs`: `application/` types other than JSON, XML, PDF, JavaScript and media playlists, the `text/` types of its `kUnsupportedTextTypes` such as `text/csv`, and types that are not text, image, audio, video, multipart or message). A page type sent with `Content-Disposition: attachment` is saved too, but that header is only in the response header artifact, so such a row still reads as a document |
| `socket` | For a WebSocket, how it stands ([WebSockets](#websockets)); else null |
| `browser_internal` | The row's scheme class is browser-internal (16 to 20, [native network v3](native-network-v3.md#scheme-class)); without a scheme class, not `loader_observed`, a host-only target and a single-label host other than `localhost`, as WebUI loads are |

`type` follows the pinned `blink::mojom::ResourceType`; a request whose type says
only "other" is classed by its MIME type, and a memory-cache row by its Blink
`ResourceType`.

A start or a redirect to a hostless URL (`data:`, `myapp:`) or of a scheme other
than the web's names its scheme, as `scopedNetworkTarget` does: `data:` alone,
with its target child the whole URL, or `chrome://host`. A scheme that the record
does not say is `other:` or `unknown:` ([scheme class](native-network-v3.md#scheme-class)).

Each row also names its root event (`request_started`, else
`request_initiated`, else the first record with a request ID), the
`(session_id, process_id, request_id)` members whose records form it with their
record counts, and the byte boundaries of its first record and
after its last. Record counts include the lifecycle records and their children
(`request_target`, `request_body`, `response_body`, header blocks, cookie
lists, `request_initiator_stack`, `navigation_initiator_link`,
`request_tab_link`, `request_extension_link`, `request_watch_match` and
`websocket_opened`, `websocket_messages` and `websocket_closed`). A link
is no member; the row's
`tab_link`, `tab_ids` and `extension_id` carry it. Reading a row's records is `get_events` per member with `category=network`,
`after=first_offset` and the member's `records` as `limit`: the browser's
`artifact` acknowledgements share the request ID and are not counted.

Paths and targets are captured text, present only when the session retained
request content (protocol/native-network-v2.md). Consumers insert them as text.

### WebSockets

A WebSocket ([native WebSocket v1](native-websocket-v1.md)) is a row like any
other, of type `socket`: its `request_started` has loader kind 12, or it is a
renderer start with the scheme `ws` or `wss` that the page's own security
refused, which the browser never saw. When a full queue lost the start, the first
`websocket_opened`, `websocket_messages` or `websocket_closed` of the request
makes the row or its type, so every connection the session counts has a row:
without any start its `path` says that it is unidentified and its `root` is that
record. Its `response_body` case is `websocket`, since a handshake has no body,
and its messages are in the log.

| `socket` field | Meaning |
| --- | --- |
| `state` | `connecting`, `open` (no end is stored), `still_open` (when the capture ended), `closed`, `failed` (never opened) or `refused` (by the page) |
| `closer` | Who ended it: `page` (also when the script gave it up before it opened, then `failed`), `server`, `network`, `page_gone`, `browser` (Shields, which `shields` then names, an extension, a policy or a check of the browser), `still_open` or `page_policy`; null without an end |
| `refusal` | Why the page's own security refused it, else null |
| `clean`, `code`, `net_error`, `handshake_status` | As its `websocket_closed` says; null when it does not |
| `sent`, `received` | `messages`, `bytes`, `wire_bytes` (null when the browser did not see the size of each) and `lost`, the messages that are not stored whole |
| `segments`, `segments_not_stored` | Of its message log. A segment that the list of stored artifacts holds is stored, also when an `artifact_capture_failed` names it |
| `contents` | `kept`, or `sizes_only` in a session without content |

While a connection is open the numbers come from the segments stored so far; its
`websocket_closed` has the last word. The tables behind this (layout 8,
`websocket/schema.sql`) are the same in the event index, which counts them for
the summary and the completeness verdict. They hold one row per connection and
one per segment, never one per message.

`connections` in every answer is `recorded` (a `websocket_recorder` record is
stored), `contents` and `others_counted`. A session without that record did not
look for WebSockets.

## Bounds and coverage

| Bound | Value | When reached |
| --- | --- | --- |
| Folding per read | 200 ms | `index.complete` is false; the backend's indexer folds the rest in 250 ms slices, so a read waits for the index at most one slice |
| Record size | 4,096 bytes | A longer line is counted in `index.malformed_records` and hides nothing else |
| Page | 500 rows | `limit` is clamped; `offset` pages the rest |
| Tab facet preview | 8 domains | The tab's `domains_truncated`; `facets.domains` with that `tab_id` lists every one |

None of these drops a row. A store indexed for the first time answers with the
rows indexed so far and `index.complete` false until the indexer reaches its end.
`wait_ms` waits for that on the server
([Session request index](http-api.md#session-request-index)). The 200 ms and
250 ms slices start once the index database is open, so opening or creating it
on a busy machine does not use them up.

Answers built from the index (the backend map's cache and the header, cookie and
provenance ETags) are keyed by the epoch and byte position the index had reached,
besides the stores, so an answer read while the index was behind is never served
for a later position.

A record that names `network` and is not valid JSON or fails event validation
is counted in `index.malformed_records`, and so is any line that is not a whole
JSON object or is longer than a record, since it may have lost those bytes. The
rows before and after such a line are served as ever, and the `malformed_lines`
check of `get_session_summary` names its byte range. A complete object without the
bytes `network` is not parsed and is not counted: it cannot be told from a
record of another category.

### Per-request detail reads

`get_request_headers`, `get_request_cookies` and `get_request_stack` read the
bytes the index names for a request (from the first to the last record of each
row that has it as a member) instead of the newest window, so a request stays
readable after more than 64 MiB of newer events. Without a row they read the
newest 64 MiB. `get_cookie_provenance` spans a session and has no byte range;
the index keeps the byte range of every `script_cookie` record of a session and
of every `cookie_list` record of its indexed requests (layout 3), and the read
folds them all in store order. Each distinct list is read once and keeps only
the asked name's cookies, and each distinct script position resolves to source
once, so the answer costs the session's cookie records, not a scan. Its
`coverage` and `script_coverage` are not complete only while the index is still
catching up with the store.

Each answer carries `coverage`:

| Field | Meaning |
| --- | --- |
| `scope` | `request_range` the request's indexed bytes answered the question, read to their end or to the newest record asked for; `store` the whole store was read; `bounded_range` only part was read |
| `complete` | Absence in this answer is a fact: the read covered its whole scope, or found the one newest record it was asked for |
| `scan_start`, `scan_end`, `store_end` | Decimal byte offsets of the read and the file length |
| `limited` | The record limit stopped the read before its scope ended |
| `budget_exhausted` | The 64 MiB budget stopped the read before its scope ended |
| `malformed_lines` | Lines in the read that were not valid events: counted and skipped, so a damaged record does not fail the answer |

An index still catching up with the store cannot prove a request ended, so its
range reads as `bounded_range`. When `complete` is false, an empty list or a
missing row is unknown. `get_request_stack` then reports status `outside_scan`
instead of `not_recorded`, and a frame reports reason
`script_identity_outside_scan` instead of `script_identity_missing` when its
identity was not found while the index is still catching up.

## Index file

The index is a private (0600) SQLite database beside the store,
`<store>.requests-v2`, with its write-ahead log (`index_db`). Each fold commits
the rows it changed with the byte offset they describe, so a crash keeps an
index that matches its offset, and reads never wait for a periodic write. It
holds one row per request (the folded row, plus the columns that queries
filter, sort and count by), the members of each row, the correlation keys, the
worker tab sets, the script identities, the `script_cookie` byte ranges, the
indexed byte offset, the store's device and inode, SHA-256 digests of the
first and the last 4 KiB before that offset, and the store's length and times
when it was read. A script identity is kept per process, isolate and script
ID, as its record names them (since layout 5; earlier ones kept those of a
worker under the main isolate, where workers with the same script ID replaced
each other). An index of another row layout is rebuilt. A version 1 `<store>.requests-v1` file
is removed.

On every call the backend checks that identity and both digests against the
store. A truncated, rewritten or replaced store discards the index, rebuilds it
from byte 0 and changes `index.epoch`, also when the change lands while the
index is reading the store: the digests it records are those of the bytes it
indexed, never a later read of the file. So does an edit in place, which keeps
the length and changes the times. The time the file's metadata changed is one
of them, so an edit that puts the modification time back is noticed too, and a
store whose permissions changed is indexed again although its bytes did not. An
edit that is followed by an append before the next call is noticed only when a
read reaches a record it moved. A matching index is reopened after a
restart (`index.reopened`), so reopening a session reads only records appended
since. When the store's directory cannot hold the database, such as read-only
evidence or a full disk, the index lives in a private temporary directory for as
long as the backend runs: it starts from a copy of the index the folder already
has, `index.persisted` is false and `index.persist_error` says why. When that
directory cannot hold it either, as on a machine whose only disk is full, the
index is kept in memory. A disk that fills while the index grows does the same,
and the read that met it is answered. The temporary directory goes when the
backend stops. One that a killed backend left is removed by the next backend that
starts, which knows by a lock in it (`owner.lock`) that no live process owns it.

The index is a cache of the store, so it never stands in the way of it. A file
that is damaged, cut off or another program's is deleted and built again, when
it is opened or, for damage that only a later read reaches, before that read is
answered. An action (POST) is never run twice for it: only its look into the
index is. The same holds for the other indexes: `<store>.events-v1`,
`<trace store>.edges-v1`, `<signal store>.profiles-v1`,
`manifest.jsonl.lookup-v1` and those of a recording in `recording-index/`. Each
can be deleted at any time while no backend runs; the next one builds it again.

Capture clear removes the index before it truncates the stores. The index holds
the same sensitive paths as the store and is never exported.

A query's ordered rows are kept in a temporary table, so the next page of the
same query, sort and snapshot reads its rows by position instead of sorting
again; any newly indexed record makes the next read select again.

## `GET /api/requests`

Operation `get_requests`, read-only for MCP (`analysis` effect).

| Parameter | Meaning |
| --- | --- |
| `limit`, `offset` | One page of the filtered, sorted list; `limit` 1 to 500, default 100 |
| `through` | Only requests indexed before this count; a previous `through` keeps paging the same requests. Their fields stay live, so during capture a sort or filter on a changing field can move rows across pages; capture order cannot |
| `since` | Adds `added`: matching requests indexed at or after this count |
| `sort`, `order` | `capture`, `name`, `status`, `type`, `method`, `time`, `size` (transferred), `initiator`, `start` (first record) or `protocol`; `asc` (default) or `desc` |
| `q` | The Traffic filter grammar below |
| `failed`, `invert`, `hide_internal`, `third_party` | `1` keeps failed rows, inverts `q`, hides `browser_internal` rows, or keeps third-party rows |
| `from_ns`, `to_ns` | Rows whose first record is at or before `to_ns` and last at or after `from_ns` |
| `tab_id`, `domain`, `type` | Exact filters; `tab_id` matches any of a row's `tab_ids`, `tab_id=extension:<id>` the rows of that `extension_id`, and `tab_id=unattributed` the rows with neither |
| `named` | At most 64 `session:process:sequence` root events that also match `q` (researcher names) |
| `locate` | At most 4 row IDs; `located` maps each to its position, or null |

Ties and rows without a sort value keep capture order; rows without a value sort
last in both directions. Text keys compare case-folded, then exactly, each by
Unicode code point, so the order is the same in every language; the domains of
`facets.domains` compare exactly. Traffic keeps this order for the rows it lists
before the index answers. `time` compares the displayed microseconds.

`q` is lowercased and split on whitespace. A word `key:value` with a key below
and a valid value is a token; `-` before it negates it. Any other word starting
with `-` excludes rows whose `method path status` contains the rest. The
remaining words, joined by single spaces, must appear in `method path status`
unless the row's root is `named`. `invert=1` with a non-empty `q` keeps the rows
that fail this.

| Token | Matches |
| --- | --- |
| `domain:` | The domain, or the domain without its port; `*` matches any run of characters |
| `method:` | The method |
| `status-code:` | A numeric status, 1 to 3 digits |
| `larger-than:` | `transfer_size` known and above the value; `k` and `m` multiply by 1,024 and 1,048,576; 1 to 9 digits |
| `mime-type:` | `mime_type` |

A third-party row has a tab and a site that differs from the site of that tab's
latest `main_frame` row at or before its first record. A site is the host without
its port, lowercased: an IP literal or single label is itself, else the last two
labels, or three when the last is two letters and the one before at most three.
There is no public suffix list, so this is an approximation.

The answer has exact `total`, `matching` and `through`, `failed` (failed
requests in the snapshot), `facets.tabs` (count, first time, up to 8 domains and
`page`, the `path` of the newest `main_frame` row (the page the tab shows) or null, per tab, a linked row counted in each of its tabs, extension traffic under
`extension:<id>` and a row with no owner under tab `0`) and `facets.domains` (every domain within the `tab_id` filter with its count), `sizes` (the
matching rows' summed `transfer_size` and `resource_size`, and in
`transferred_unknown` and `resources_unknown` how many of them each total leaves
out because that size is null), `headers_lost` (`requests`, the matching rows
whose own `headers_lost` is not empty, `cookies_only`, those of them that lost no
headers, and `parts`, how many of them list each `{part, reason}`), `hidden_internal`
(rows `hide_internal` removed that every other filter admitted), `timeline`
(first start, last record and 120 equal buckets of starts over the rows every
filter but the time range admits), `index` coverage, the `query` echo and
`requests`. It has an ETag unless initiator frames were left for a later
answer; an unchanged index and query answer 304.

## Traffic

The table mounts one block of at most 500 rows inside padding for the rest and
moves it as the viewport nears an edge, so every request is reachable by
scrolling. It asks the index for that block. Counts, the footer sizes, the timing
strip, tab chips, domain options, filters and search come from the index;
`apps/research-ui/traffic_filter.js` applies the same rules to the newest window. Newest requests come first by default,
and rows that arrive above a scrolled viewport do not move it. Selecting a row
whose records are not all in the newest window reads them as above. Until the
index first answers, and when it cannot be read before then, Traffic uses the
newest window and says so. A failed later read keeps the last rows.
