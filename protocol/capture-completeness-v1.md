# Capture completeness v1

`reb-capture-completeness-v1` lets a stored session say, from its files alone,
whether it holds everything its capture produced. Before it, a session could
count the gaps it could see (the hole count of `get_session_summary`) but not
the loss it could not: records missing at the start or the end of a stream, a
broker killed with unwritten records, a receiver killed half way through an
artifact, a full disk, a clear. The verdict is one of:

| Verdict | Meaning |
| --- | --- |
| `complete` | Every record that could prove completeness is present and agrees, and nothing was dropped, refused or left out. |
| `complete_with_named_exclusions` | Everything that was captured is here, and the only omissions are ones the session's settings made on purpose, each named with its count. |
| `incomplete` | Something is proven missing, or a record needed to show completeness is itself missing. |

A missing record never reads as complete. A session recorded before these
records existed is `incomplete` with causes that say so; asking about it is not
an error.

## Causes

Each cause has a `code`, a `certainty`, a plain `message`, usually a `count`,
and the process, stream or evidence it touches:

| Certainty | Meaning |
| --- | --- |
| `loss` | Evidence is proven absent. |
| `unproven` | A record needed to show completeness is missing, so nothing can be claimed either way. |
| `exclusion` | Left out on purpose and named. |

The verdict is `incomplete` when any cause is a `loss` or `unproven`,
`complete_with_named_exclusions` when every cause is an `exclusion`, and
`complete` when there is none. `GET /api/session/completeness`
(`get_session_completeness`) returns the whole answer; `get_session_summary`
carries the verdict, how the capture ended and the cause codes under
`completeness`. The answer holds counts, identifiers and reasons only.

## The browser's end record: `capture_stream_end` (type 54)

A producer writes a record for each span of an event stream when the span ends.
It is an ordinary event in category `runtime`, in `events.jsonl`, with a
64-byte payload (`include/reb/capture_stream_end.hpp`). Version 1,
little-endian, every unnamed byte zero:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 2 | `version`, 1 |
| 2 | 2 | `size`, 64 |
| 4 | 2 | `reason`: 1 `clean_stop`, 2 `process_exit`, 3 `session_expired`, 4 `browser_shutdown`, 5 `stalled`, 6 `reconfigured` |
| 6 | 2 | reserved |
| 8 | 4 | `stream_process_id`, the process whose stream this ends; not 0 and not the broker's |
| 12 | 4 | reserved |
| 16 | 8 | `first_sequence`, at least 1 |
| 24 | 8 | `last_sequence`, at least `first_sequence - 1` (equal to it for an empty span) |
| 32 | 8 | `queue_drops`: numbers in the span whose events a full queue refused |
| 40 | 8 | `burned_sequences`: numbers used for something that is not an event |
| 48 | 8 | `refused_events`: events turned away at admission after taking a number |
| 56 | 8 | `unpublished_events`: numbers issued for events the process was still writing when it died |

`protocol/capture-stream-end-v1.vectors.json` holds fixed payload bytes with
the fields they decode to, and bytes a reader must refuse. The C++ header's
test, the backend's decoder and the evidence store validator read that one
file, and the browser overlay's header test reads it too, so a writer and a
reader that disagree on an offset fail one of them.

The envelope carries nothing a stream end could use: `flags`, `scheme_class`,
`loader_kind`, `encoded_data_length`, `decoded_body_length`, `status_code`,
`error_code`, `resource_type` and the initiator fields are zero. The record
takes the number `last_sequence + 1` in the stream that carries it. That
stream is the writer's own: the browser process writes the record for a
renderer that died, from the renderer's shared memory, with `reason` 2 and
`stream_process_id` naming the renderer.

### How a reader reads the records of a stream

A record describes one span, the numbers `first_sequence` to `last_sequence`.
A stream has one span or several, and a reader keeps every record and checks
each, never only the last.

- A `stalled` record (reason 5) describes the span when its producer gave up
  waiting for room, not where it finished. A later record of the same stream
  with the same `first_sequence`, a `last_sequence` that is not lower and
  counters that are not lower restates it and replaces it. A stalled record
  nothing restates leaves the stream unproven (`stream_stalled`).
- A `reconfigured` record (reason 6) ends a span whose counters are final. The
  producer replaced or disabled the queue and may go on in another span. The
  next span starts at `last_sequence + 2` when the stream carried the record
  itself (the record took `last_sequence + 1`) and at `last_sequence + 1`
  otherwise.
- Spans of one stream must not overlap, and no number between two spans may
  be unaccounted for. Stored events that lie outside every declared span are a
  cause too, as is a first span that begins after a stored event.

The ledger a reader closes for each span is

```text
issued = last_sequence - first_sequence + 1
issued = stored + queue_drops + burned_sequences + refused_events + unpublished_events
```

where `stored` is the distinct sequences of that stream in the store, events
and gap markers, inside `[first_sequence, last_sequence]`. The sum is exact:
numbers neither stored nor explained are `stream_records_missing`, and a sum
beyond `issued` is a cause too (`stream_ledger_overclaims`), because counts
that cannot all be true prove nothing. The arithmetic does not wrap: counters
of any size are added as 128-bit numbers. `unpublished_events` above zero is
always loss (`events_unpublished`). `burned_sequences` above zero is a number
the store cannot show was not an event, so it is a cause of its own
(`burned_numbers_unverified`, unproven): the verdict never reads complete on a
producer's word alone that numbers were skipped. Browsers through v0.6.0 burn
one number for each request body they read, and a count cannot tell a burned
number from an event that was lost and reported as burned, so a session whose
end records name any burned number reads incomplete. A browser that numbers
only events reads complete.

Because the range comes from the producer and not from the stored records,
loss before the first stored record and after the last one is visible, which
the hole count `high - low - (seen - 1)` cannot do. A stream with no end record
has its interior holes counted but not blamed.

The broker stores the record like any other valid one and applies neither the
category mask nor the session deadline to it: it accounts for what the session
recorded and is not an observation. A malformed one is refused with reason
`typed_payload` like any other record, and a producer's `broker_refusal`
remains refused. The event index (`reb-event-index-v1/10`) folds each record
into `capture_end_spans`, one row per record, and the verdict reads the rows,
so a second record of a process never hides the first.

A session whose stream has no end record says `browser_end_missing`: the
browser did not report its final counts, so loss at the start or end of that
stream cannot be ruled out. When the broker stopped while the browser was
still connected, the cause says the browser could not have sent them. The
Brave overlay that writes these records is a later change; until then every
browser session reads `incomplete` for this reason, which is true.

The broker counts the end records it accepted (`counters.stream_ends`) and the
store holds them: a store with fewer than the broker accepted is
`end_records_lost` (loss), one with more is `end_records_unexplained`
(unproven). A browser that connected and authenticated but delivered no record
(`connection.records_received` 0) is `connection_delivered_nothing`, because a
stream that has neither an event nor an end record is invisible to the store.
The index must also reach the byte count the broker's stop record names
(`index_short_of_stop_record`), so a lagging index is never read as a short
store.

## The broker's stop record

`<events store>.broker-stop-v1.json`, for example
`events.jsonl.broker-stop-v1.json`, beside the event store. It is a fixed
4096-byte file, JSON padded with spaces and a final newline, created when the
broker starts (after truncating its stores) with a `"state":"running"` record.
The broker rewrites it in place as its last act and syncs it. The blocks are
already allocated, so the final record lands on a full disk too (checked on a
full APFS volume). A broker that is killed leaves the running record, which a
reader takes as an unclean end.

```json
{"schema":"reb-broker-stop-v1","state":"stopped","clean":true,
 "reason":"stop_signal","detail":"","mode":"socket","session_id":"7",
 "browser_connected":true,
 "connection":{"authenticated":true,"records_received":14},
 "drain":{"attempted":true,"completed":true,"records":12,"partial_bytes":0},
 "stores":{"events_bytes":10093,"events_lines":14,"origin_trace_lines":12,"request_signal_lines":2},
 "durability":{"synced":true,"full_sync":true},
 "counters":{"accepted":14,"invalid":0,"refusals_recorded":0,"category_rejected":0,
  "expired":0,"sequence_gaps":0,"sequence_gaps_saturated":false,"queue_drops":0,
  "queue_drops_saturated":false,"sequence_tracking_evictions":0,"evicted":0,"stream_ends":1},
 "origin_trace_index":{"indexed_events":0,"emitted_edges":0,"evicted_events":0},
 "request_signal_index":null}
```

`state` is `running`, `stopped` or `failed`. `reason` is one of
`end_of_stream`, `stop_signal`, `session_expired`, `store_write_error`,
`read_error`, `authentication_rejected`, `session_mismatch` and
`truncated_input`. `clean` is true only for an ending the broker reached by
itself with its final sync confirmed.

### How the broker ends a connected session

What the broker does after it is told to stop depends on whether the browser
goes with it:

- **SIGTERM or SIGINT** end the session, and the launcher stops the browser
  first (see below). The broker keeps reading until the browser closes the
  connection, up to 30 seconds (`--drain-seconds`, a test option), because a
  browser that is shutting down writes its stream end records last and a quiet
  moment is not the end. `drain.completed` is true only if the connection
  reached end of stream with no partial record left in the buffer. A browser
  that stays silent and connected past the bound, or a connection that ends
  inside a record (`drain.partial_bytes` above 0), leaves
  `broker_drain_incomplete` (unproven); a partial record that is not part of a
  drain is `broker_partial_record` (loss).
- **SIGUSR1** asks the broker to stop capturing while the browser keeps
  running, and **the session deadline** closes the broker while the browser may
  still be sending. Both read until end of stream, 250 ms with nothing
  arriving, or 2 seconds, and report `drain.completed` false when the browser
  is still connected, because it can still send what the broker no longer
  reads.

The broker judges a record by the time the record carries, not by when it
arrived: a record made before the deadline that arrives after it is evidence of
the session and is stored, within a 5 second allowance after the deadline
(`SessionPolicy::kExpiryAllowanceNs`). A record whose own time is at least
5 seconds past the deadline is expired and counted (`records_expired`). A
record that is itself invalid is judged by its arrival, and a stream end record
is exempt from the mask and the deadline. The record's time and the broker's
deadline are read from the machine's monotonic clock; on a machine where the
browser's clock stops during sleep and the broker's does not (macOS), the
difference is every second the machine slept, and a record then looks earlier
than it was. The broker keeps it, so the browser's own deadline remains the
limit that stops capture, and the broker's is a second check.

The broker syncs the event store at least once a second while unsynced data
waits, and uses `F_FULLFSYNC` once at the end where the platform has it
(`durability.full_sync`). A write error to a store ends the broker with
`store_write_error` and the errno in `detail`.

The launcher stops the browser before it signals the broker on every path:
`scripts/live-session/cleanup.sh` signals the browser, waits for it to exit
for up to 20 seconds (`REB_BROWSER_STOP_GRACE_SECONDS` can only shorten it),
kills it if it is still running, and only then stops the analyzer, the broker
and the receiver. The broker's 30 second bound is longer
than that grace, so a browser the launcher is still waiting for is still being
read.

### A stop record must have the whole shape

The verdict reads a number from a stop record only if the record has the shape
its writer gives it: every group, every field, the right type, a known `state`
and a known `reason`. A record that lacks a group or field, holds a text where
a count belongs or names an unknown state is `broker_stop_invalid` (or
`receiver_stop_invalid`), with the first problems named, and is never read as
zero counts. A running record's required shape is only what a killed process
would have written.

## The receiver's stop record

`receiver-stop-v1.json` inside the artifact store, the same fixed 4096-byte
in-place record, schema `reb-receiver-stop-v1`. It carries `state`, `clean`,
`reason` (`end_of_input`, `stop_signal`, `accept_error`, `invalid_input`),
`connections`, `streams` (`opened`, `finished`, `aborted`, `abandoned`,
`open_at_stop`, `dropped_after_refusal`), `artifacts`, `refusals` (`invalid`,
`sensitive_rejected`, `conflicts`, `io_errors`, `disk_reserve`), `recovery`
(streams and manifest bytes an earlier killed receiver left, found at start)
and `durability`. The running record keeps `recovery`, so a receiver killed
after a recovery does not erase that an earlier one was killed.

A receiver that starts in a store whose record was written by an earlier
receiver of the same session carries that record's `recovery` forward: the
streams removed and manifest bytes recovered are summed, and
`recovery.earlier_runs_killed` counts earlier receivers whose record still said
`running`. A restarted receiver therefore never erases what an earlier run
lost, and `earlier_receiver_killed` (unproven) and
`earlier_receiver_streams_lost` (loss) stay in the verdict. A killed receiver
leaves its half-written streams as `artifact-<id>.part` files in the store
folder itself (not in `blobs/`), and the next receiver removes and counts them;
until then the reader counts them on disk.

## The capture configuration

`capture-configuration-v1.json` beside the event store, written by the
launcher before the broker starts, whole or not at all (temporary file and
rename). It holds booleans, numbers, the browser's reported support states and
the SHA-256 of the module allowlist and invocation site files, never a path,
socket, token or secret:

```json
{"schema":"reb-capture-configuration-v1","complete_recording":false,
 "artifact_receiver":true,"category_mask":4095,"category_mask_complete":true,
 "duration_limited":false,"duration_seconds":null,
 "captures":{"request_content":true,"canvas_images":true,"wasm_dispatch":true,
  "wasm_call_indirect":true,"wasm_every_record":false,"request_stacks":true,
  "promise_stacks":false,"js_invocation_sites":false,"browser_internal":false,
  "extension_traffic":false},
 "support":{"request_stacks":"on","promise_stacks":"off","js_invocation":"unknown"},
 "limits":{"wasm_samples_per_function":null,"wasm_samples_per_indirect_site":null,
  "wasm_function_allow":null,"wasm_function_deny":null,
  "wasm_module_allowlist_sha256":null,"js_invocation_sites_sha256":null,
  "artifact_disk_reserve_mib":null}}
```

Every entry of `captures` that is `false`, and a category mask that is not
the full 4095, is a named exclusion (`captures_disabled`). Every other limit that
narrows what is recorded is a named exclusion too (`capture_limits`): a sample
count, the function deny or allow list, the module allowlist hash, the site file
hash, and `duration_seconds` when `duration_limited`. A session recorded under
them reads `complete_with_named_exclusions`, never `complete`, and the cause
lists which limits applied. `artifact_disk_reserve_mib` is a safety margin for
the receiver and not a limit on what is recorded. A configuration whose schema,
`captures`, `limits`, `category_mask_complete` or `duration_limited` is missing
or of the wrong type is `configuration_unreadable`. `complete_recording` is
recorded as set; the recording mode's own guarantees are not judged here.
`artifact_receiver: false` tells the reader not to expect a receiver record.

## The clear journal

`<events store>.cleared-v1.jsonl`, beside the event store. The clear appends
one line and syncs the file and its directory before it deletes anything, and a
journal that cannot be written stops the clear:

```json
{"schema":"reb-clear-journal-v1","time_unix_ms":1765000000000,"events_bytes":10093,"origin_trace_bytes":2200,"request_signal_bytes":400}
```

A session with a journal is `incomplete` (`evidence_cleared`, with the number
of clears and the bytes removed) for as long as the journal exists. A store
shorter than the broker wrote is `store_truncated` only when no clear explains it.

## Cause codes

| Code | Certainty | Raised when |
| --- | --- | --- |
| `capture_running` | unproven | The backend sees the broker, or a writer holds the session's lock: counts are not final. |
| `broker_stop_missing`, `broker_stop_unreadable` | unproven | No usable broker stop record: an old session, or a broker killed before it created one. |
| `broker_not_stopped` | unproven | The record still says `running` and no writer holds the lock: the broker was killed. |
| `broker_stopped_unclean` | unproven | The broker stopped abnormally. |
| `broker_stop_invalid`, `receiver_stop_invalid` | unproven | The stop record lacks a group or field, holds the wrong type or names an unknown state. |
| `broker_sync_failed`, `broker_drain_incomplete` | unproven | The final sync was not confirmed, or the drain ended with the browser still connected or a record cut short. |
| `broker_partial_record` | loss | The broker's buffer held part of a record when it stopped. |
| `connection_delivered_nothing` | unproven | A browser authenticated and the broker read no record from it. |
| `end_records_lost` | loss | The broker accepted more end records than the store holds. |
| `end_records_unexplained` | unproven | The store holds more end records than the broker accepted. |
| `index_short_of_stop_record` | unproven | The event index stops short of the bytes the broker's stop record names. |
| `store_write_failed` | loss | A write to the event store failed (full disk, lost volume). |
| `store_truncated` | loss | The store is shorter than the broker wrote and no clear explains it. |
| `store_missing` | loss | The store is gone. |
| `store_extended` | unproven | The store is longer than the broker wrote: something wrote after the stop. |
| `torn_last_record` | loss | The store ends with a record that was never completed, and no writer is active. |
| `store_unreadable` | loss | The index cannot read past a record; later records are not counted. |
| `index_behind` | unproven | The event index has not caught up; the counts describe part of the store. |
| `malformed_records` | loss | Stored lines that are not valid events. |
| `evidence_cleared` | loss | The clear journal exists. |
| `records_expired` | loss | Records arrived after the session deadline and were not stored. |
| `refusals_unrecorded` | loss | The broker refused more records than it stored refusals for. |
| `broker_refusals` | loss | Records the broker refused at validation; a `broker_refusal` stands in for each. |
| `queue_drops`, `broker_queue_drops` | loss | A queue was full: markers in the store, the end records' counts, or the broker's own queue. |
| `named_gap` | loss | A capture limit named a gap (one cause per category and reason). |
| `counters_saturated` | unproven | A drop or gap counter reached its limit, so totals are a floor. |
| `browser_end_missing` | unproven | A stream the store holds has no end record. |
| `no_streams` | unproven | The store holds no stream, so there is nothing to rest a claim on. |
| `stream_records_missing` | loss | The ledger leaves events the browser issued that the store lacks. |
| `stream_ledger_overclaims` | unproven | The counts of a span add up to more than it issued. |
| `burned_numbers_unverified` | unproven | An end record names burned numbers, which cannot be told from lost events. |
| `events_unpublished` | loss | A process died with events it had numbered but not published. |
| `span_overlap`, `span_counters_regress` | unproven | Two spans of a process overlap, or a restating record's counters are lower. |
| `span_gap` | loss | Numbers between two spans are neither stored nor in a span. |
| `records_outside_spans` | unproven | Stored events lie outside every declared span. |
| `events_refused_at_admission` | loss | The browser turned away events after they took a number. |
| `stream_stalled` | unproven | A `stalled` end describes a moment, not the end. |
| `receiver_stop_missing`, `receiver_stop_unreadable` | unproven | No usable receiver stop record, and the configuration does not say there was no receiver. |
| `receiver_running`, `receiver_not_stopped`, `receiver_stopped_unclean`, `receiver_sync_failed` | unproven | The receiver is running, was killed, stopped abnormally or could not confirm its sync. |
| `earlier_receiver_killed` | unproven | A receiver of this session was killed before the one that stopped. |
| `artifact_streams_lost`, `earlier_receiver_streams_lost`, `artifact_streams_aborted` | loss | Streams the receiver held open, dropped, or was told to abort, or left by an earlier killed receiver. |
| `artifacts_refused` | loss | The receiver refused artifacts (invalid, conflict, write error or disk reserve). |
| `artifact_capture_failed`, `request_content_not_retained` | loss | Artifact captures failed, or content a session keeps was not retained (the summary's checks, with their reasons). |
| `configuration_missing`, `configuration_unreadable` | unproven | No usable capture configuration, so exclusions cannot be told from loss. |
| `no_event_store` | unproven | There is no event store. |
| `captures_disabled` | exclusion | Captures the configuration switched off. |
| `capture_limits` | exclusion | A sample count, list, hash or time limit that narrowed what was recorded. |
| `capture_exclusion` | exclusion | Browser-internal evidence the capture counted instead of recorded (`capture_exclusion` records). |
| `buffers_left_out` | exclusion | Buffers the capture leaves out on purpose. |
| `category_mask` | exclusion | Records of categories the session's mask leaves out. |
| `sensitive_artifacts_withheld` | exclusion | Artifacts withheld because they hold credentials. |

## What it cannot see

The verdict rests on the records above and states what is missing, not what is
true of the page. It reads a stream's loss from the browser's own end records,
so it can show only what those records and the store agree on:

- A record the browser never numbered, or loss inside the browser before its
  own counters, is invisible.
- A process that died without a browser to write its end record is
  `browser_end_missing`.
- A connection the broker never accepted because the stop signal arrived
  first is not seen; the launcher stops the browser before the broker so the
  connection is normally made and drained long before.
- A browser that stays connected and silent past the broker's drain bound has
  its last records unread, named by `broker_drain_incomplete`.
- A power loss can still cost the last second of events that the broker had not
  synced; a broker that stops cleanly syncs them, and one that is killed is
  reported as killed.
- A burned number cannot be shown to be a burned number, so the verdict is
  `incomplete` whenever an end record names one.
