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
| `complete_with_named_exclusions` | Everything that was captured is here, and the only omissions are ones the session's settings made on purpose or that lie past its end, each named with its count. |
| `unproven` | Nothing is proven missing, but a record that would show completeness is missing, disagrees or was not read, so completeness cannot be claimed. |
| `incomplete` | Something is proven missing: at least one cause is a `loss`. |

`complete_with_named_exclusions` is a whole capture, not a warning. Every
default session ends there at best, because browser-internal and extension
traffic are off unless asked for, and a reader (the app's footer words it as
`Capture complete` in the same tone as `complete`) shows it as whole and lists
what was left out on purpose one click away.

A missing record never reads as complete, and a verdict whose only causes are
unproven never uses the word of a proven loss: a reader who sees `incomplete`
may rely on evidence being absent, and one who sees `unproven` learns only that
the session cannot prove itself. A session recorded before these records
existed is `unproven` with causes that say so; asking about it is not an error.

A `complete` or `complete_with_named_exclusions` answer carries a `qualifier`
when the artifact files the receiver stored were found present, with the sizes
the manifest names, but their contents were not read back and compared with
their SHA-256 digests: `stored files present, contents not checked`
([the artifact store](#the-artifact-store-is-compared-with-the-receivers-record)).
It is null otherwise.

## Causes

Each cause has a `code`, a `certainty`, a plain `message`, usually a `count`,
and the process, stream or evidence it touches:

| Certainty | Meaning |
| --- | --- |
| `loss` | Evidence is proven absent. |
| `unproven` | A record needed to show completeness is missing, so nothing can be claimed either way. |
| `exclusion` | Left out on purpose, or past the end of the capture, and named. |

The verdict is `incomplete` when any cause is a `loss`, `unproven` when there
is no loss and any cause is `unproven`, `complete_with_named_exclusions` when
every cause is an `exclusion`, and `complete` when there is none. `GET
/api/session/completeness` (`get_session_completeness`) returns the whole
answer; `get_session_summary` carries the verdict, the qualifier, how the
capture ended and the cause codes under `completeness`. The answer holds
counts, identifiers and reasons only.

A `count` is what the message says it is. Where that is not lost records the
cause has a `unit`: a `named_gap` or `sample_policy_excluded` counts `records`,
`sampling_windows` (the renderer names a Wasm sampling reason once per window,
however many executions the window left out), `guest_adapter_configurations`,
`evicted_answers` or `renderer_processes` (one that ended with
[counts it still held](native-stream-end-v1.md#the-last-counts)). For windows of `br_table` or `call_indirect` the cause also
has `stream_executions_left_out`: how many executions all windows of that stream
refused, from its [overflow records](native-wasm-dispatch-v1.md#overflow-identities).
Those name neither a reason nor, past a window's first 32, a site, so the number
is of the stream and not of the reason or a site. It is a lower bound, and when no
record holds one the message says so. A cause about a file of the session names it (`file` or
`files`, paths in the session folder).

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
| 12 | 4 | `excluded_events`: numbers in the span whose records the browser left out because of a session rule (below) |
| 16 | 8 | `first_sequence`, at least 1 |
| 24 | 8 | `last_sequence`, at least `first_sequence - 1` (equal to it for an empty span) |
| 32 | 8 | `queue_drops`: numbers in the span whose events a full queue refused |
| 40 | 8 | `burned_sequences`: numbers used for something that is not an event |
| 48 | 8 | `refused_events`: events turned away at admission after taking a number |
| 56 | 8 | `unpublished_events`: numbers issued for events the process was still writing when it died |

`excluded_events` is for the records the browser leaves out on purpose after a
page process already gave them a number: the requests of extension workers, and
of service workers no page used (`capture_exclusion` classes 65 and 68,
[native network v3](native-network-v3.md#capture_exclusion-type-36)). The
browser counts them and the page never does. It is 32 bits wide; a count that
does not fit goes in `refused_events`, so it can never hide a loss. The field
was reserved zero in earlier drafts and the version stays 1, because no browser
that wrote the record has shipped. An exclusion must be backed by evidence: the
browser also writes `capture_exclusion` records, one cumulative count per
process and class, so a reader accepts `excluded_events` above zero as a named
exclusion (`events_excluded`) only where the session holds such a record for
that process. Without one the numbers are `events_excluded_unbacked`
(unproven), because a stream end alone could call any loss an exclusion.

Two choices here are made on purpose, and the reasons are the contract:

- **The count is the browser's, and no bound is guessed for it.** One request
  can write one record or hundreds (a WebSocket writes one per frame), so a
  reader that capped `excluded_events` by "records per request" would either
  refuse a true count or hide a false one. The exclusion records count requests
  and this field counts numbers of the stream, so the two are never compared
  for equality; the reader asks only that the process the count describes
  wrote an exclusion record, and the cause names the count and the classes.
- **The backing record must travel in the stream that carries the end
  record.** The `capture_exclusion` record names the process it describes in
  `initiator_process_id` and is written by the browser process, which is also
  the process that writes the end record for a renderer (see below). A record
  found in a page's own stream proves nothing, because a page is the one party
  that is not trusted to say what was left out of its own stream. The reader
  therefore looks for the record under the carrier of the span (the process
  whose stream holds the end record) and the process the count describes
  together, and a record in any other stream leaves the count
  `events_excluded_unbacked`.

`protocol/capture-stream-end-v1.vectors.json` holds fixed payload bytes with
the fields they decode to, and bytes a reader must refuse. The C++ header's
test, the backend's decoder and the evidence store validator read that one
file, and the browser overlay's header test reads it too, so a writer and a
reader that disagree on an offset fail one of them.

The envelope carries nothing a stream end could use: `flags`, `scheme_class`,
`loader_kind`, `encoded_data_length`, `decoded_body_length`, `status_code`,
`error_code`, `resource_type` and the initiator fields are zero. The record
takes the number `last_sequence + 1` in the stream that carries it, and a
reader checks it: an end record that took another number means numbers were
issued after the count was read, so records lost between the count and the
record would show in no ledger (`end_record_number_off`, unproven). That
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
  otherwise. It is not the end of the stream: a stream whose last span is
  `reconfigured` has no record that closes what it recorded after that, and
  reads `stream_not_closed` (unproven) however whole the earlier spans are.
- Spans of one stream must not overlap, and no number between two spans may
  be unaccounted for. Stored events that lie outside every declared span are a
  cause too, as is a first span that begins after a stored event.
- Every stream numbers its records from 1, so the first span of a stream
  that reports `first_sequence` above 1 leaves the numbers before it in no
  span: they were issued and nothing accounts for them. That is
  `stream_starts_late` (unproven), listing the stream and its first number.
  It is not a loss, because nothing shows the numbers were events.

The ledger a reader closes for each span is

```text
issued = last_sequence - first_sequence + 1
issued = stored + queue_drops + burned_sequences + refused_events + unpublished_events
                 + excluded_events
```

where `stored` is the distinct sequences of that stream in the store, events
and gap markers, inside `[first_sequence, last_sequence]`. The sum is exact:
numbers neither stored nor explained are `stream_records_missing`, and a sum
beyond `issued` is a cause too (`stream_ledger_overclaims`), because counts
that cannot all be true prove nothing. The arithmetic does not wrap: counters
of any size are added as 128-bit numbers. `unpublished_events` above zero is
always loss (`events_unpublished`). `excluded_events` above zero closes the
ledger like the others and is a named exclusion or unproven as above, never a
loss, and never a reason to read `stream_records_missing` away: the numbers the
store lacks beyond it are still missing. `burned_sequences` above zero is a number
the store cannot show was not an event, so it is a cause of its own
(`burned_numbers_unverified`, unproven): the verdict never reads complete on a
producer's word alone that numbers were skipped. Browsers through v0.6.0 burn
one number for each request body they read, and a count cannot tell a burned
number from an event that was lost and reported as burned, so a session whose
end records name any burned number reads `unproven`, or `incomplete` if
anything else was lost. A browser that numbers only events reads complete.

Because the range comes from the producer and not from the stored records,
loss before the first stored record and after the last one is visible, which
the hole count `high - low - (seen - 1)` cannot do. A stream with no end record
has its interior holes counted but not blamed.

The broker stores the record like any other valid one and applies neither the
category mask nor the session deadline to it: it accounts for what the session
recorded and is not an observation. A malformed one is refused with reason
`typed_payload` like any other record, and a producer's `broker_refusal`
remains refused. The event index (`reb-event-index-v1/24`) folds each record
into `capture_end_spans`, one row per record, and the verdict reads the rows,
so a second record of a process never hides the first.

A session whose stream has no end record says `browser_end_missing`: the
browser did not report its final counts, so loss at the start or end of that
stream cannot be ruled out. When the broker stopped while the browser was
still connected, the cause says the browser could not have sent them. The
Brave overlay that writes these records is a later change; until then every
browser session reads `unproven` for this reason, which is true.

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
{"schema":"reb-broker-stop-v2","state":"stopped","clean":true,
 "reason":"stop_signal","detail":"","mode":"socket","session_id":"7",
 "browser_connected":true,
 "connection":{"authenticated":true,"records_received":14},
 "drain":{"attempted":true,"completed":true,"kind":"session_end","browser_open":false,
  "records":12,"stream_ends":1,"partial_bytes":0},
 "stores":{"events_bytes":10093,"events_lines":14,"origin_trace_lines":12,"request_signal_lines":2},
 "durability":{"synced":true,"full_sync":true},
 "counters":{"accepted":14,"invalid":0,"refusals_recorded":0,"category_rejected":0,
  "expired":0,"sequence_gaps":0,"sequence_gaps_saturated":false,"queue_drops":0,
  "queue_drops_saturated":false,"named_gaps":0,"sequence_tracking_evictions":0,"evicted":0,
  "stream_ends":1},
 "origin_trace_index":{"indexed_events":0,"emitted_edges":0,"evicted_events":0},
 "request_signal_index":null}
```

`counters.queue_drops` is what full queues refused, summed over the gap records
that carry a count. `counters.named_gaps` counts the gap records that name a
producer's reason, such as a sampling window that filled: an omission the
producer declares, which is no drop. `reb-broker-stop-v1`, which brokers wrote
before the two were apart, has no `named_gaps` and counts each of them as one
`queue_drops`; a reader of such a record takes out the named gaps the store
holds. The file keeps its name, and a reader accepts both schemas.

`drain.kind` is `session_end`, `capture_stop` or `deadline` (what ended the
session, below), `drain.browser_open` is true when the browser was still
connected when the drain gave up, and `drain.stream_ends` counts the stream end
records the drain itself read. `browser_connected` is true when a browser
connection was open at the stop signal.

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
  running (`drain.kind` `capture_stop`): it reads until end of stream, 250 ms
  with nothing arriving, or 2 seconds.
- **The session deadline** (`drain.kind` `deadline`) closes the broker while
  the browser is still running and still sending. The broker's time starts when
  the browser has authenticated, and the browser's just before it connects, so
  the two deadlines agree however long the browser took to start; before that,
  the broker waits for a browser for as long as the session may take. The
  browser ends its own streams at its deadline, with `session_expired` end
  records, and the broker waits for them: unless one arrived before its own
  deadline, up to the 5 second allowance after it
  (`SessionPolicy::kExpiryAllowanceNs`) for the first, then 250 ms with
  nothing arriving, counting each that it reads there in `drain.stream_ends`.
  It does not wait for the browser to close, because the browser is not closing.

  Both leave the browser connected, because it can still send what the broker
  no longer reads, and `drain.completed` is false. That is what the session
  asked for, not a lost record, so it is a named exclusion
  (`browser_running_at_stop`) when nothing was cut short. What the store can
  prove without an end record is narrower: a stream whose lowest stored
  number is 1 and that has no sequence hole is whole from 1 up to its highest
  stored number N, and only that is named, by `streams_open_at_stop`
  (exclusion, with N in `recorded_whole_up_to` and in the message): "recorded
  whole up to N, and the capture stopped while the browser ran on". A stream
  with a hole, or one that does not start at 1, is `browser_end_missing`
  (unproven) as without the stop, because records may have been lost before
  the stop and the store cannot say. Records the stop cut away leave no
  stream in the store; they are covered by `browser_running_at_stop`, and a
  process that stored nothing is not listed anywhere in the answer. A record cut short
  (`drain.partial_bytes` above 0) is `broker_drain_incomplete` (unproven) as
  before. The browser half of the deadline contract, writing
  `session_expired` end records at its deadline, belongs to the browser
  change (the complete-recording lane); until a browser writes them, a session
  that ends by its deadline names its open streams and reads
  `complete_with_named_exclusions` at best.

A broker's own account must also add up. Every record the broker read from
the socket is counted once as accepted, invalid (refusals included),
`category_rejected` or `expired`, so `connection.records_received` equals those
four, and a difference is `broker_records_unaccounted` (loss: records the
broker read and neither stored nor counted) or, when the counters are the
larger, `broker_counters_exceed_records` (unproven). A broker reading standard
input counts no connection, and a broker that ended with `session_mismatch` or
`store_write_error` stopped in the middle of a batch, so neither is held to
the sum. The stop record's `session_id` must be the session the store holds
streams of (`stop_record_other_session`, unproven), and the receiver's must
agree with the broker's (`stop_records_disagree_on_session`, unproven); both
are checked only for the socket modes, where a service is bound to a session.

`category_rejected` records were read, counted and not stored, and they
took sequence numbers in the browser's stream, so they appear in a stream's
ledger as numbers the store lacks. They are the named `category_mask`
exclusion and are not a loss: `stream_records_missing` takes the broker's
`category_rejected` count off the total the ledgers leave missing, and says how
much it took (`explained_by_category_mask`). The allowance is taken off the
total and not per stream because a rejected record is not tied to a stream in
the stop record; it can only hide as many lost numbers as the broker says it
turned away, and never more than the ledgers lack.

### The store's lines against the broker's count

The broker counts the lines it handed to the event store
(`stores.events_lines`): one for each accepted record and one for each refusal
it recorded, so `counters.accepted + counters.refusals_recorded` must equal it
(`broker_line_counts_disagree`, unproven, otherwise). Equal bytes do not show
equal lines: a line replaced by another of the same length, or two lines
joined and one added, keeps the byte count. Once the index has folded the
whole store and the store's length is the one the broker wrote, the lines the
index counted are held to the broker's count:

| Cause | Certainty | Raised when |
| --- | --- | --- |
| `store_lines_missing` | loss | The store holds fewer non-blank lines than the broker says it wrote. |
| `store_lines_extra` | unproven | It holds more: something other than the broker wrote them. |
| `refusal_records_differ` | unproven | The `broker_refusal` records the index found are not the number the broker says it recorded. |

Lines are counted, not records, so a line written twice or a duplicate
identity (below) still adds to the count the broker is held to. A store whose
index is still behind is not compared.

A store that is gone while the broker's stop record is there is `store_missing`
(loss): the record says how many bytes were in it. Without that record nothing
says there ever was one, and the answer is `no_event_store` (unproven).

An index beside the store describes it as it was read. A store that is as long
as it was and was written since was changed in place, so it is indexed again,
and what the change broke is counted as it would have been the first time. The
store's times are kept with the lines they describe, and the time its metadata
changed is one of them, so an edit that puts the modification time back is
noticed too ([how](request-index-v2.md#index-file)).

### The derived stores

The broker also writes `origin-trace.jsonl` (the links between events) and
`request-signals.jsonl` (the signal profile of each request). Both are made
from the events, so losing one loses no evidence. But traces and profiles are
read from them, and without them those answers read as if nothing led to an
event or a request had no profile. The stop record says how many lines the broker
wrote to each, so for a broker that stopped, with no clear, they are held to it:

| Cause | Certainty | Raised when |
| --- | --- | --- |
| `derived_store_missing` | unproven | The file is gone and the broker wrote lines into it. |
| `derived_store_damaged` | unproven | It cannot be read, holds another number of lines than the broker wrote, or lines that are not JSON. |
| `derived_store_unchecked` | unproven | It was not read to its end in the time given. Ask again. |

An origin trace over a missing `origin-trace.jsonl` says so in its
`no_predecessor` gap, and a request signal profile over a missing
`request-signals.jsonl` is an error that names it, never "no profile".

### Lines, accepted records and the index agree

Three counts of the same store must agree: the lines the index folded, the
accepted count of the stop record (plus the refusals it recorded) and the
distinct `(session, process, sequence)` identities the index kept. The first
two are the checks above. The third closes the class that equal counts cannot
see: two records with one identity (a line written twice, or a second process
that took the process id of one that ended and numbered its records from 1
again) leave the line count right and every ledger wrong, because the second
record overwrites the first in a stream's sequence set. The index counts every
line that carries an identity it already held (`duplicate_event_identity`,
unproven, with the count), and a store that has any is never read `complete`.

**Telling two instances of one process id apart is not possible from the
stored records.** Nothing in an event or in the stream end payload names the
process instance, so a reused id reads as `duplicate_event_identity` and
`span_overlap` (both unproven), never as a clean second stream. The field that
would fix it, an instance id in the end record, would change the payload that
the browser overlay and the vectors fix; it is left to the browser lane, and
the verdict stays `unproven` until then, which is the honest reading.

While the event index has not caught up with the store, the verdict says so
(`index_behind`, unproven) and reports nothing computed from the events: not
the ledgers, the streams, the line counts or the artifact ids, because the
part not yet read may hold the end records and the records their counts need.
It never reports a loss from the unindexed part either. Ask again in a moment.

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
kills it if it is still running, and only then stops the broker and the
receiver. The analyzer comes after them, because it looks at the complete stores
once more before it ends. The broker's 30 second bound is longer than that
grace, so a browser the launcher is still waiting for is still being
read. The receiver is signalled last and the launcher waits 5 seconds for it,
which is shorter than the broker's bound on purpose: the browser is already gone
by then, so what is left to read is what its connections already sent. On
SIGTERM the receiver accepts every connection the system still holds for it
(a browser that connected and sent before the signal, whose connection the
receiver had not yet accepted), reads each to its end or to 250 ms with nothing
arriving, and stops after at most 3 seconds, inside the launcher's 5. A
connection that closed before it was accepted is still read; an acknowledgment
that cannot be sent to a browser that has gone is not a reason to drop the
stream, which is stored and counted as unsynchronized. A receiver that
reaches the 3 second bound counts the streams it had not finished in its
stop record (`abandoned` or `open_at_stop`), which `artifact_streams_lost`
names, so what the bound cuts is a loss in the verdict and never a silent one.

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
`connections`, `streams` (`opened`, `finished`, `aborted`, `aborted_empty`,
`aborted_stored`, `abandoned`, `open_at_stop`, `dropped_after_refusal`),
`aborted_streams` (see [Aborted streams](#aborted-streams)), `artifacts` (`accepted` in this run,
`manifest_bytes` the whole manifest's size at the stop, which the reader holds
the store to), `refusals` (`invalid`,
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

### Aborted streams

The browser opens a stream before it knows what will come, so it aborts some
that hold nothing to lose: a response or request body that turned out empty, and
a response body whose bytes an earlier artifact already holds (its event names
that artifact and says it is shared). An abort frame's `value` says which:
`0` no reason, `1` nothing to store, `2` already stored.

The receiver believes a reason only when the stream's own bytes show it. `1`
counts as `aborted_empty` when the stream holds no byte; `2` counts as
`aborted_stored` when the SHA-256 of its bytes names a blob in the store. Both
are the named exclusion `artifact_streams_not_needed`. Every other aborted
stream, with no reason or a false one, stays `artifact_streams_aborted` (loss),
and `aborted_streams` names the first 16: `artifact_id`, `creator_event_id`
(`0` when the sender had not named it), `kind` and `bytes` received. A record
without the two counts is from before the receiver checked, and all of its
aborts are losses.

## The artifact store is compared with the receiver's record

A stop record that says the receiver accepted three artifacts proves nothing
until the store shows three. The reader opens `manifest.jsonl` and the blobs it
names and holds them to the record, for a receiver that stopped and is not
running:

- **The manifest.** Fewer lines than `artifacts.accepted`, or fewer bytes than
  `artifacts.manifest_bytes`, or no manifest at all, is
  `artifact_manifest_short` (loss, counting the missing lines). More is
  `artifact_manifest_grown` (unproven: something wrote after the stop). Lines
  that do not read as an artifact record (what every read of an artifact by its
  id takes for one: version 1, its identifiers, a known kind, `byte_size`, a
  lowercase 64 hex `sha256` and `content_path` equal to
  `blobs/<sha256>.bin`), a line longer than a manifest line can be, a last
  line that never ended and a line that repeats an artifact id are
  `artifact_manifest_damaged` (unproven). The cause names the first such line.
  An artifact it names cannot be read by its id; every other artifact can. A
  manifest that cannot be opened, or is a link, is
  `artifact_manifest_unreadable` (unproven).
- **The blobs.** Every blob the manifest names must be a regular file of the
  size the entry names: a missing one is `artifact_blobs_missing` (loss), one
  of another size, a link or one that cannot be read is
  `artifact_blobs_changed` (loss).
- **The contents.** Reading every blob back and hashing it costs disk and time,
  so a plain read does not do it. `GET /api/session/completeness?verify=contents`
  does: one answer reads as much as its time allows (8 seconds) and carries on
  where it stopped in the next, and a blob whose SHA-256 is not its name is
  `artifact_blobs_corrupt` (loss). Blobs whose contents were read and match are
  remembered by size, modification time and inode, so a later answer that does
  not ask still says they were checked while the files are the ones that were
  read. Until every blob was, an answer that would read `complete` carries the
  `qualifier` `stored files present, contents not checked`, and one that was
  cut short by its time says how far it got (`artifact_store_unchecked` is
  unproven when the manifest could not be read to its end in the time given).
  A blob that looked right to the plain read and cannot be read when the
  contents are asked for (permissions, a lost volume) is
  `artifact_blobs_unreadable` (unproven): it is there, so it is neither missing
  nor changed, and nothing proves what it holds.
- **How long a finished read is kept.** A read that has not reached the end
  of the manifest carries on from where it stopped however long ago it was
  made, as long as the manifest and the blobs folder are the ones it read
  (their size, modification time and inode). A finished read is kept until the
  manifest or the blobs folder changes, so a removed or added file is seen at
  once, and is made again after ten minutes (`RECHECK`) so that a blob changed
  in place, which changes neither, is seen too; the older answer stays until the
  new read has finished, so a store too large for one answer does not read
  differently on alternate reads. A read that asks for the contents is made
  again every time it is asked, and the blobs it already proved cost a stat.
  A blob rewritten in place with the same size is seen by `verify=contents`
  or by the ten-minute read, not by a plain answer in between.

### Artifact ids the events name

The comparison above starts from the receiver's own record, so it cannot see an
artifact the receiver never counted: a connection it did not read before it
stopped, a manifest line that was never written. The events can. An event
that carries an artifact id in its header says the browser meant to store that
artifact: the request and response body records, the header-block and cookie-list
records, the Wasm and JavaScript dispatch records (`interpreter_artifact_id`,
`dispatch_loss_artifact_id`), `artifact_captured`, and `artifact_capture_failed`
(whose `EmitResult` carries the id it allocated, or none). The event index
keeps one row per id named (`artifact_refs`, with whether a failure named it)
and the verdict holds the set to the manifest's ids once the index has caught
up, the manifest was read to its end with no damaged line, and the capture is
no longer running:

> every artifact id an event names must be in the manifest, or be explained.

An id that is neither is `artifact_ids_unaccounted` (loss), counting the ids
and naming the lowest eight. What explains an id: an `artifact_capture_failed`
event that names it (the browser's own account, which is the cause
`artifact_capture_failed`, except for the reason below); the receiver's counts of what it refused or did not
finish (`invalid`, `conflicts`, `io_errors`, `disk_reserve`,
`sensitive_rejected`, `streams.abandoned`, `open_at_stop`,
`dropped_after_refusal`, and `aborted` less `aborted_empty` and
`aborted_stored` (no event names an artifact for those), and the stream files an earlier killed
receiver left), each of which is a cause of its own and is taken off the count;
and a named `artifact_channel_lost` gap, which says the browser lost the
channel and stopped reporting each capture (the answer's
`receiver.artifact_ids.explained_by`). The class is closed by the rule, not by a
list of causes: whatever the receiver's counters do not account for is a loss.
One reason of `artifact_capture_failed` says nothing was lost:
`capture_ended_before_acknowledgment` names a transfer the receiver had not
answered when the capture ended, such as the part of a response that was still
open. The manifest settles it. An id it holds is stored and is no cause; an id
it does not hold once the receiver has stopped is counted as
`artifact_capture_failed` (loss) with that reason; and while the capture runs or
the ids cannot be compared it is `artifact_answers_missing` (unproven).

A script or module that was cut short is stored as it arrived and says so
([how](native-network-v3.md#scripts-and-modules-cut-short)). What the network
broke off is no loss of the capture, so it is no cause; a full ring that refused
the end of a service worker's answer is one of its own.

The reverse (a manifest entry no event names) is not a cause: an artifact the
analyzers wrote, or one whose event was refused, is still stored.

### Script texts the records name

A `script_compiled` record names its text by SHA-256 and carries no artifact id,
so the rule above cannot see a text that never arrived. The record goes through
the shared ring, which outlives the renderer, and the text through a message,
which does not: a page that ends right after an `eval` leaves the record and
takes the text along, and no process is left to report it. So the digests are
held to the manifest too, under the same conditions (the index has caught up,
the manifest was read to its end with no damaged line, the capture is no longer
running, the channel was not lost):

> every text a record says was sent (retention `queued` or `duplicate`) must be
> a stored source or body with its SHA-256.

One that is not is `script_text_missing` (loss), counted once for each distinct
text. A text the browser saw fail has an `artifact_capture_failed` cause beside
it, which names the reason. Texts that could not be looked up are
`script_text_unchecked` (unproven); the summary's `script_sources` says why.
This is the summary's own join
([native compiled scripts v3](native-compiled-scripts-v3.md#join-and-missing-text)),
so the two agree.

The response's `receiver.artifact_store` summarizes what was found: the
manifest's state, bytes, entries and damaged lines, the blobs missing and
changed, and the state of the contents (`nothing_stored`, `not_checked`,
`checking`, `checked` or a mismatch count). A store that is being written (the
receiver is running) is not compared.

## The capture configuration

`capture-configuration-v1.json` beside the event store, written by the
launcher before the broker starts, whole or not at all (temporary file and
rename). It holds booleans, numbers, the browser's version and reported support
states and the SHA-256 of the module allowlist and invocation site files, never
a path, socket, token or secret:

```json
{"schema":"reb-capture-configuration-v1","browser_version":"157.1.99.57",
 "complete_recording":false,
 "light_recording":false,"artifact_receiver":true,"category_mask":4095,"category_mask_complete":true,
 "duration_limited":false,"duration_seconds":null,
 "shields_lists":{"state":"off","default_list_version":null,
  "default_list_sha256":null,"components":0,
  "custom_filters":0,"subscribed_lists":0},
 "captures":{"request_content":true,"canvas_images":true,"wasm_dispatch":true,
  "wasm_call_indirect":true,"wasm_every_record":false,"request_stacks":true,
  "promise_stacks":false,"js_invocation_sites":false,"browser_internal":false,
  "extension_traffic":false},
 "support":{"request_content":"on","canvas_images":"on","wasm_dispatch":"on",
  "wasm_call_indirect":"on","request_stacks":"on","promise_stacks":"off",
  "js_invocation":"unknown"},
 "limits":{"wasm_samples_per_function":null,"wasm_samples_per_indirect_site":null,
  "wasm_function_allow":null,"wasm_function_deny":null,
  "wasm_module_allowlist_sha256":null,"js_invocation_sites_sha256":null,
  "artifact_disk_reserve_mib":null}}
```

`browser_version` is the version of Brave the launcher started, read from the
browser itself. Its first number is Chromium's major version, and Chromium
renumbers some of the values an event records (cookie reasons, for one) between
major versions, so an answer that names them says when its names are of another
one (`chromium_names_note`, [HTTP API](http-api.md)). It is null when it could not
be read, and a configuration from before it has no such key. It does not change
the verdict.

`shields_lists` says whether Shields blocked by filter lists. The launcher writes
it as `off` or `loading`, and replaces the file once with `loaded` or
`not_confirmed` when Brave has started. `custom_filters` and `subscribed_lists`
count the filters of the profile's own that apply beside them, without their text;
a configuration written before they were counted has neither. It does not change the verdict: a script
that Shields blocked did not run, so nothing of it was captured or lost, and
`complete` never says that a page behaved as it would in another browser. A
configuration from before it has none and stays readable
([filter lists](../docs/development/brave-filter-lists.md)).

A capture that needs the browser's help is only recorded if the browser has it,
and asking for it from a browser without it records nothing: Chromium ignores
a switch it does not know. `support` is what the launcher found out, one of
`on`, `off`, `armed`, `browser_unsupported` or `unknown`: the V8 flags
(`wasm_dispatch`, `wasm_call_indirect`) are required at start and so are
`on` or `off` by the flag; the others are looked for as switch names in the
browser's own image before it starts (`request_content`, `canvas_images`,
`request_stacks`, `promise_stacks`, `js_invocation`). A capture that was asked
for and whose support is `browser_unsupported` is a named exclusion
(`captures_unsupported`), and one that was asked for and whose support is
neither `on` nor `armed` is `capture_support_unconfirmed` (unproven): the
verdict never reads a capture as recorded because it was switched on.

Every entry of `captures` that is `false`, and a category mask that is not
the full 4095, is a named exclusion (`captures_disabled`). Every other limit that
narrows what is recorded is a named exclusion too (`capture_limits`): a sample
count, the function deny or allow list, the module allowlist hash, the site file
hash, and `duration_seconds` when `duration_limited`. A session recorded under
them reads `complete_with_named_exclusions`, never `complete`, and the cause
lists which limits applied. `artifact_disk_reserve_mib` is a safety margin for
the receiver and not a limit on what is recorded. A configuration whose schema,
`captures`, `limits`, `category_mask_complete` or `duration_limited` is missing
or of the wrong type is `configuration_unreadable`. `complete_recording` set
makes the recording part of the verdict
([the complete recording](#the-complete-recording)), and so does
`light_recording` ([the light recording](#the-light-recording)). A configuration
from before light recording has no such key and reads as false; one that sets both
is `configuration_unreadable`.
`artifact_receiver: false` tells the reader not to expect a receiver record,
unless the session folder holds a receiver's stop record or manifest, which
contradicts it (`configuration_contradicts_store`, unproven) and keeps the
receiver expected.

**The configuration is read whole, never by what it happens to contain.** The
launcher writes every field below with the type shown, so every one is
required: an empty `captures: {}` or `limits: {}`, a missing key, a boolean
that is a string, a `support` value that is not one of the five states, a
`category_mask_complete` that disagrees with `category_mask` (4095 is the full
mask), or a `duration_seconds` that is neither a whole number nor null makes the
configuration `configuration_unreadable` (unproven), and the cause lists each
problem in words. The required keys are, for `captures`,
`request_content`, `canvas_images`, `wasm_dispatch`, `wasm_call_indirect`,
`wasm_every_record`, `request_stacks`, `promise_stacks`, `js_invocation_sites`,
`browser_internal` and `extension_traffic`; for `support`, `request_content`,
`canvas_images`, `wasm_dispatch`, `wasm_call_indirect`, `request_stacks`,
`promise_stacks` and `js_invocation`; and for `limits`, `wasm_samples_per_function`,
`wasm_samples_per_indirect_site`, `wasm_function_allow`, `wasm_function_deny`,
`wasm_module_allowlist_sha256`, `js_invocation_sites_sha256` and
`artifact_disk_reserve_mib`. A reader that treated an empty group as "nothing
switched off" would read a session whose configuration was cut short as
`complete`, which is why an unreadable configuration is unproven and never a
clean one.

## The complete recording

A session started with `complete_recording` (`REB_COMPLETE_RECORDING=1`) stores
every step its pages' scripts took, Wasm branches included, in `recording/`
([native-recording-stream-v1.md](native-recording-stream-v1.md)). It takes no
Wasm dispatch samples unless asked, so its `wasm_dispatch`,
`wasm_call_indirect` and `wasm_every_record` captures are `false` without being
named in `captures_disabled`: what they sample is in the streams. The verdict
never decodes those streams. When the session ends, the launcher stops the
recorder and runs `reb-recording-verify`, which checks conditions 1 to 4 of
"Complete" in that contract from the recording's files alone, and stores its
JSON report in the session folder, beside `recording/`, as
`recording-verification.json` (`reb-recording-verification-v1`). The report
already holds the browser's own counts of what it could not tell the recorder
(`--browser-status`) and the recorder's reasons. The verdict judges that report
and the browser's own gap events, and only when the capture configuration says
`complete_recording` is true:

| What the files say | Cause |
| --- | --- |
| The report says the recording is complete and is the report of this session's recording on disk. | None. The verdict can be `complete`, with the qualifier `recording checked by conditions 1 to 4 of its contract, not by the decoder`. |
| The report says it is not complete, or its manifest lists no stream. | `recording_incomplete` (loss): the verifier's reasons in its own words, how many streams are whole, and the first streams that are not, with the first condition each fails. |
| The browser wrote `recording_rings_unavailable`, `recording_ring_limit_reached` or `recording_process_without_probe` (category `artifact`): a renderer ran with no ring or no probe. | `recording_incomplete` (loss), the same cause, with the events and their counts under `events`. |
| The session or its recorder is still running. | `recording_not_judged_yet` (unproven). |
| The session has ended and there is no report. | `recording_report_missing` (unproven). |
| The report is not valid JSON, is not `reb-recording-verification-v1`, lacks a field, holds one of the wrong type, or contradicts itself (it says complete while a stream is not whole, or counts whole streams wrongly). | `recording_report_unreadable` (unproven); the cause lists each problem. |
| The report's session, the manifest's and the broker's stop record's are not one session. | `recording_of_another_session` (unproven). |
| The report is older than the manifest, counts another number of streams than the manifest lists, read a manifest the folder no longer holds, or found none where the folder holds one. | `recording_report_stale` (unproven). |
| The browser counted renderer processes of its own pages (`webui_renderer` exclusion records). | `recording_renderers_excluded` (exclusion). |

A report that says the recording is not complete is a loss whatever its
reason: the manifest was not closed, a stream was not whole, a thread found no
ring, the browser could not reach the recorder. The cause lists the verifier's
reasons verbatim (at most 16, with how many were left out). Its `count` is the
larger of the streams that are not whole and the reasons the verifier gave.

**The same loss is not told twice.** The three gap events are also stored
records of category `artifact` with a reason, which the verdict otherwise
counts as `named_gap`. When `complete_recording` is true they are part of
`recording_incomplete` and not `named_gap` as well, so one cause lists both
sources: what the verifier found in the recording's files (`reasons`,
`streams_not_whole`) and what the browser said in its own timeline (`events`).
A gap event stands whatever the report says, also while the recording is not
judged yet and when the report is complete: it is the browser's own account.
The same reasons in another category, and every other named gap, stay
`named_gap`.

**Not judged yet is not a loss.** While the broker is connected or holds its
lock, or a recorder holds `recording/recorder.lock`, the report does not exist
yet and a report that does is not read: the verdict says
`recording_not_judged_yet`, beside `capture_running`. After the session has
ended, a report that is missing says `recording_report_missing`: the verifier
may still be checking the files (the launcher stops it after 15 minutes), may
have been killed, or the launcher may have died, or the session ended before a
recorder was ready. Neither is ever `complete`, and neither is read as a loss.

**A report must be about this recording.** The verifier writes it once, after
the recorder has closed the recording, so it is never older than the manifest
it read. A report that is older than the manifest was made of a recording that
was written again; one that counts another number of streams than the manifest
lists, or that read a manifest the folder no longer holds, is of another
recording. Each is `recording_report_stale` and nothing is judged from it. A
session id that differs between the report, the manifest and the broker's stop
record (when the broker's record names one) is `recording_of_another_session`.
The report's own sentences are never taken as a judgement of another session's
recording.

**The report is about files that can change.** It says what the recording was
when the session ended. So every answer about a session that has ended also
looks at the files, whatever the report says: each chunk file the recording's
manifest lists must be there, with the header and size it lists. A chunk file
that changed after the report was written is hashed again, and
`verify=contents` hashes every one, as much as its time allows and carrying on
in the next answer. What was hashed is remembered by size, modification time,
change time and inode, as for the artifact blobs.

| Cause | Certainty | Raised when |
| --- | --- | --- |
| `recording_files_missing` | loss | A chunk file the manifest lists is gone, or the manifest or the folder is while the report says there was one. |
| `recording_files_damaged` | loss | A chunk file has another header or size than the manifest lists, or does not hash to its digest. |
| `recording_files_unlisted` | unproven | The folder of a closed recording holds a stream or a chunk file its manifest does not list. |
| `recording_files_unchecked` | unproven | A chunk file changed after the report and was not hashed again in the time given. Ask again. |

Each names the files (`files`, at most 16, then `files_omitted`), and
`recording.files` counts them with how many chunk files the manifest lists and
how many were read back. Damage that leaves a file's size and times as they
were, as a failing disk does, is found only by `verify=contents`.

**What is left out on purpose is named.** The browser's own pages (WebUI) run
no code of the target and get no ring; the browser counts each renderer process
of them in a `capture_exclusion` record, and the verdict names that count
(`recording_renderers_excluded`) as an exclusion, never a loss. The recording
contract names one more limit, renderers of a browser context the session does
not own; nothing the browser writes names them today, so the verdict cannot
list them, and says so under "What it cannot see".

**A page that ended in its own code is named.** A page that crashes leaves a
whole stream: every word up to there is stored, and the manifest says
`producer_gone`, as it does for a tab that was closed. Two records together tell
it from a page that ended between two tasks. The verifier's report says of a
stream `ended_in_page_code` when its process went away and the last entry of the
browser into page code has no exit, and the browser's end record says that the
process exited (`process_exit`) and not that the session was stopped. The cause
`rest_of_crashed_or_closed_page` names those processes and streams. It costs the
session nothing but the word `complete`: what is not there is what the page did
not do. `list_recording_streams` gives `ended_in_page_code` for each stream, and
the app's list of stored sessions shows `Page ended mid-task`.

The records do not say more than that. A tab that is closed while its code runs
ends the same way as a crash. The browser knows which it was
(`ChildProcessTerminationInfo`: the status and the exit code its
`RenderProcessExited` observer is given) and puts neither in the end record,
whose reason 2 is the same for both.

**Nothing changes without `complete_recording`.** A configuration that says
false, or that does not say, adds no recording cause, and the three gap events
are `named_gap` as before. A `recording/` folder or a report in the folder of
a session whose configuration says there was no complete recording, or does not
say, contradicts the configuration, and is `configuration_contradicts_store` (unproven), as a
receiver's record does beside `artifact_receiver: false`.

The answer's `recording` object gives the state (`judged`, `not_judged_yet`,
`report_missing`, `report_unreadable`, `of_another_session`, `report_stale`),
what the report says, its counts of streams, whole streams and words, the
conditions it checked, the gap events and the excluded renderers, and
`sources.recording_report` says whether the report is present, absent or
unreadable.

### The light recording

A session started with `light_recording` (`REB_LIGHT_RECORDING=1`) stores what
came into its pages from outside and no step
([the light stream](native-recording-stream-v1.md#the-light-stream)). Every row of
the table above holds for it: a stream that is cut, a renderer with no ring or a
report of another recording costs the same verdict, because one lost input makes a
replay impossible. Three things differ.

- The verifier never calls a light recording complete. When every stream is
  sound, none marks an input as not kept and at least one is light, its report
  says `inputs_only: true`, `complete: false` and gives no reason, and the
  verdict adds `recording_steps_not_recorded`, an exclusion. The best verdict of
  such a session is therefore `complete_with_named_exclusions`, never
  `complete`, with the qualifier `recording checked by conditions 1 to 4 of its
  contract and for inputs marked as not kept, not by the decoder`.
- The verdict judges the inputs. The verifier looks for every mark of
  [When a stream holds every input](native-recording-stream-v1.md#coverage-and-what-is-not-recorded)
  in a light stream. A stream with one makes the recording `incomplete`
  (`recording_incomplete`, loss), and the cause names the stream, its thread and
  process, and for each mark what was not kept, how often, in which kind of
  record and at which word, for example `2 content_not_described in
  host_entity, first at word 37021`. A report that has no `inputs_checked`
  comes from an earlier verifier: the answer says `inputs_checked: false`, and
  the cause and qualifier say that the inputs were not judged and name
  `list_recording_streams`.
- A light session whose recording holds steps was recorded by a browser that did
  something else than it was asked. Its state is `of_another_mode` and the cause
  `configuration_contradicts_store` (unproven), and `recording_steps_not_recorded`
  is not named, because that recording does hold steps. A complete recording whose
  streams are light is `recording_incomplete` (loss): its steps are missing.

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
| `broker_sync_failed`, `broker_drain_incomplete` | unproven | The final sync was not confirmed, or the drain ended with a record cut short or, at a session end, with the browser still connected. |
| `browser_running_at_stop` | exclusion | The capture was stopped (SIGUSR1) or reached its deadline while the browser kept running, and nothing was cut short. What it sent afterwards is not in the session, and a process that stored nothing is not listed. |
| `streams_open_at_stop` | exclusion | Streams with no end record that start at 1 and have no sequence hole, stopped under a running browser: each is whole up to `recorded_whole_up_to`. A stream with a hole or a later start is `browser_end_missing`. |
| `broker_records_unaccounted` | loss | The broker read more records from its socket than it accepted, refused, rejected or expired. |
| `broker_counters_exceed_records` | unproven | The broker's counters add up to more than it read. |
| `stop_record_other_session`, `stop_records_disagree_on_session` | unproven | A stop record is for another session than the store's streams, or the receiver's and the broker's disagree. |
| `broker_partial_record` | loss | The broker's buffer held part of a record when it stopped. |
| `connection_delivered_nothing` | unproven | A browser authenticated and the broker read no record from it. |
| `end_records_lost` | loss | The broker accepted more end records than the store holds. |
| `end_records_unexplained` | unproven | The store holds more end records than the broker accepted. |
| `index_short_of_stop_record` | unproven | The event index stops short of the bytes the broker's stop record names. |
| `store_write_failed` | loss | A write to the event store failed (full disk, lost volume). |
| `store_truncated` | loss | The store is shorter than the broker wrote and no clear explains it. |
| `store_missing` | loss | The event store is gone and the broker's stop record says it wrote one. |
| `store_extended` | unproven | The store is longer than the broker wrote: something wrote after the stop. |
| `derived_store_missing`, `derived_store_damaged`, `derived_store_unchecked` | unproven | `origin-trace.jsonl` or `request-signals.jsonl` is gone, is not what the broker wrote, or was not read to its end in the time given. |
| `torn_last_record` | loss | The store ends with a record that was never completed, and no writer is active. A last line already longer than any record is `malformed_records` instead. |
| `store_unreadable` | loss | The event index could not be brought up to the store, for a full disk or a read error; later records are not counted. |
| `index_behind` | unproven | The event index has not caught up. Nothing computed from the events is reported until it has: only what the session's files say. |
| `duplicate_event_identity` | unproven | Records carry a session, process and sequence number an earlier record held: a line written twice, or a process id reused. |
| `broker_line_counts_disagree` | unproven | The stop record's `accepted` plus `refusals_recorded` is not its `events_lines`. |
| `store_lines_missing` | loss | The store holds fewer lines than the broker says it wrote. |
| `store_lines_extra`, `refusal_records_differ` | unproven | The store holds more lines than the broker wrote, or other `broker_refusal` records than it recorded. |
| `malformed_records` | loss | Stored lines that are not valid events, with the bytes of the first three. The records around them are counted. |
| `evidence_cleared` | loss | The clear journal exists. |
| `records_expired` | loss | Records arrived after the session deadline and were not stored. |
| `refusals_unrecorded` | loss | The broker refused more records than it stored refusals for. |
| `broker_refusals` | loss | Records the broker refused at validation; a `broker_refusal` stands in for each. |
| `queue_drops`, `broker_queue_drops` | loss | A queue was full: markers in the store, the end records' counts, or the broker's count of the markers it accepted. |
| `named_gap` | loss | A capture limit named a gap (one cause per category and reason). `unit` says what `count` counts. |
| `sample_policy_excluded` | exclusion | The session's own sample policy left modules or functions out: a gap reason that ends in `_filtered` (one cause per category and reason). `unit` says what `count` counts. |
| `network_headers_unattributed` | loss | Network header blocks (`header_blocks`) and cookie lists (`cookie_lists`) arrived for requests the capture no longer tracked, so they are on no request. |
| `worker_answers_not_recorded` | loss, or unproven without request content | A service worker answered requests of a page and the answers have no record, so the headers and the body or script text the page received are not in the session. A browser before Chromium patch `0080` records none ([what a service worker answers](native-network-v3.md#what-a-service-worker-answers)). |
| `worker_race_undecided` | unproven | Requests asked the network as well as a service worker, the network's answer is recorded, and nothing in the session says that its browser records the answers of workers, so the page may have heard the worker instead. |
| `counters_saturated` | unproven | A drop or gap counter reached its limit, so totals are a floor. |
| `browser_end_missing` | unproven | A stream the store holds has no end record. |
| `no_streams` | unproven | The store holds no stream, so there is nothing to rest a claim on. |
| `stream_records_missing` | loss | The ledger leaves events the browser issued that the store lacks, beyond what the broker's `category_rejected` count explains. |
| `stream_starts_late` | unproven | A stream's first span begins above number 1, so the numbers before it are in no span. |
| `stream_ledger_overclaims` | unproven | The counts of a span add up to more than it issued. |
| `burned_numbers_unverified` | unproven | An end record names burned numbers, which cannot be told from lost events. |
| `events_unpublished` | loss | A process died with events it had numbered but not published. |
| `events_excluded` | exclusion | The browser left numbers out by a session rule, and the stream that carries the end record holds an exclusion record for each of those processes. The cause names the count and the classes. |
| `events_excluded_unbacked` | unproven | An end record names excluded events and the stream that carries it holds no exclusion record for that process. |
| `span_overlap`, `span_counters_regress` | unproven | Two spans of a process overlap, or a restating record's counters are lower. |
| `stream_not_closed` | unproven | The last span of a stream was `reconfigured` and no later record closes it. |
| `end_record_number_off` | unproven | An end record did not take the number after its span's last. |
| `span_gap` | loss | Numbers between two spans are neither stored nor in a span. |
| `records_outside_spans` | unproven | Stored events lie outside every declared span. |
| `events_refused_at_admission` | loss | The browser turned away events after they took a number. |
| `stream_stalled` | unproven | A `stalled` end describes a moment, not the end. |
| `receiver_stop_missing`, `receiver_stop_unreadable` | unproven | No usable receiver stop record, and the configuration does not say there was no receiver. |
| `receiver_running`, `receiver_not_stopped`, `receiver_stopped_unclean`, `receiver_sync_failed` | unproven | The receiver is running, was killed, stopped abnormally or could not confirm its sync. |
| `earlier_receiver_killed` | unproven | A receiver of this session was killed before the one that stopped. |
| `artifact_streams_lost`, `earlier_receiver_streams_lost`, `artifact_streams_aborted` | loss | Streams the receiver held open, dropped, or was told to abort without a reason that holds, or left by an earlier killed receiver. |
| `artifacts_refused` | loss | The receiver refused artifacts (invalid, conflict, write error or disk reserve). |
| `artifact_manifest_short`, `artifact_blobs_missing`, `artifact_blobs_changed`, `artifact_blobs_corrupt` | loss | The manifest has fewer lines or bytes than the receiver's record, or a blob it names is gone, another size or (with `verify=contents`) not its digest. |
| `artifact_ids_unaccounted` | loss | Events name artifact ids that no manifest entry holds and no failure event, receiver count or lost channel explains. |
| `script_text_missing` | loss | Records say script texts were sent to be stored, and no stored source has their SHA-256. |
| `script_text_unchecked` | unproven | Script texts the records name were not looked up in the whole manifest. |
| `artifact_blobs_unreadable` | unproven | A stored file looked right to the plain read and could not be read when the contents were asked for. |
| `artifact_manifest_grown`, `artifact_manifest_damaged`, `artifact_manifest_unreadable`, `artifact_store_unchecked` | unproven | The manifest is longer than the record says, holds lines that are not records or repeat an artifact id, cannot be opened, or could not be read to its end in the time given. |
| `requests_without_end` | exclusion | Requests the browser started that have no recorded end, once the capture is over: they were still running, or the network service that carried them was stopped. Everything that had arrived is stored, and whether that was the whole answer is not known; the row's `response_body` says so (`unobserved`, `partial`). WebSockets are not among them, since `connections` tells how each stood. |
| `long_data_urls` | exclusion | URLs with no server, such as the `data:` URL of an image inside a page, longer than the 116 bytes a row keeps. The row has the length and the start ([request targets](native-network-v2.md#request_target-type-23)). The message says how many are the text of a canvas image the session keeps whole. |
| `script_data_urls` | unproven | Such URLs that a script asked for, as with a `fetch()` of one. No document holds one a script made, so the rest of it is in the session only when the text of a stored script does, which is not checked. |
| `artifact_capture_failed`, `request_content_not_retained` | loss | Artifact captures failed, or content a session keeps was not retained (the summary's checks, with their reasons). |
| `artifact_answers_missing` | unproven | The receiver had not answered some transfers when the capture ended, and the manifest's ids cannot be compared yet, so whether those artifacts are stored is not known. |
| `configuration_missing`, `configuration_unreadable` | unproven | No usable capture configuration, or one that lacks a key the launcher always writes or holds one of the wrong type, so exclusions cannot be told from loss. |
| `configuration_contradicts_store` | unproven | The configuration says no receiver ran and the folder holds a receiver's record or manifest, or does not say there was a recording and the folder holds a `recording/` folder or its report, or a light session's recording holds steps. |
| `recording_incomplete` | loss | A complete recording whose verification report says it is not complete, holds no stream, or whose browser wrote a recording gap event. |
| `recording_files_missing`, `recording_files_damaged` | loss | A file of the recording is gone, or is not what the recording's manifest lists. |
| `recording_files_unlisted`, `recording_files_unchecked` | unproven | The recording's folder holds a file its manifest does not list, or a chunk file that changed after the report was not hashed again yet. |
| `recording_not_judged_yet` | unproven | A complete recording while the session or its recorder runs. |
| `recording_report_missing` | unproven | A complete recording of an ended session with no verification report. |
| `recording_report_unreadable` | unproven | The report is not valid, not what the verifier writes, or contradicts itself. |
| `recording_of_another_session` | unproven | The report, the manifest and the broker's record do not name one session. |
| `recording_report_stale` | unproven | The report is older than the manifest or counts another number of streams. |
| `recording_steps_not_recorded` | exclusion | A light recording: the outside inputs are stored and the steps are not, by choice. |
| `recording_renderers_excluded` | exclusion | Renderer processes of the browser's own pages, which get no ring. |
| `rest_of_crashed_or_closed_page` | exclusion | A page's process exited before the session was stopped, while the page's code ran: it crashed, or was closed in the middle of a task. What happened up to there is recorded. |
| `no_event_store` | unproven | There is no event store and no broker stop record that says there was one. |
| `captures_disabled` | exclusion | Captures the configuration switched off. |
| `captures_unsupported` | exclusion | Captures asked for from a browser that does not have them. |
| `capture_support_unconfirmed` | unproven | Captures asked for whose support the launcher could not confirm. |
| `capture_limits` | exclusion | A sample count, list, hash or time limit that narrowed what was recorded. |
| `capture_exclusion` | exclusion | Browser-internal evidence the capture counted instead of recorded (`capture_exclusion` records). |
| `connections_not_recorded` | exclusion | No `websocket_recorder` record: this browser did not record or count WebSocket, WebTransport and WebRTC connections, or, with one that lacks bit 2, it did not count the last two. `kind` names what nothing looked for ([native WebSocket v1](native-websocket-v1.md#what-a-session-says-it-left-out)). |
| `websocket_messages_lost` | loss | Messages of a WebSocket of which no byte or not every byte is stored, each counted once: `count`, and in `sent` and `received`. `segments` counts the segments of the message logs that are not there. |
| `buffers_left_out` | exclusion | Buffers the capture leaves out on purpose. |
| `category_mask` | exclusion | Records of categories the session's mask leaves out. |
| `sensitive_artifacts_withheld` | exclusion | Artifacts withheld because they hold credentials. |
| `artifact_streams_not_needed` | exclusion | Aborted streams the receiver checked held nothing, or bytes already stored. |

## Numbers two parts both know, and which are not compared

The verdict compares a number with another one only where a difference can
only mean loss or a record that was not written by the part it names. These
pairs are compared: the broker's records read, handled and lines written
against the store; the end records accepted against the end records stored;
every span's issued numbers against what is stored and counted; the receiver's
accepted artifacts, manifest bytes and blobs against the manifest and the files;
the artifact ids and the script texts the events name against the manifest; the
broker's stop record against the bytes of the store and the lines of the two
derived stores; the configuration's captures and limits against the support the
browser reported; and, for a complete recording, the verification report against
the manifest it read (session, number of streams, age) and against the broker's
session, and that manifest against the chunk files. These pairs are left out on
purpose, each with the reason:

| Pair | Why it is not compared |
| --- | --- |
| `capture_exclusion` records against `excluded_events` | Different units: requests against numbers of a stream (a WebSocket writes one record for each frame). The backing is the presence of a record in the carrier's stream. |
| The broker's `sequence_gaps` against the index's holes | The broker tracks a bounded number of streams (`sequence_tracking_evictions`) and does not track the records its category mask turned away, so the two are not equal even in a complete session. The per-span ledger is the exact form of the same check. |
| `expired` against numbers the ledgers lack | Expired records took numbers in the browser's streams, so both show them, and both are loss. The word of the verdict is the same, and the counts describe different things (records the broker turned away; numbers a stream lacks). They are not subtracted from one another. |
| The receiver's `streams.opened` against what it finished, aborted, abandoned or left open | Both numbers are one record's own, not two parts of the session. The manifest against `artifacts.accepted` is the check of what the receiver stored. |
| The report's words against the events' counts | A recording's words are V8's, and an event is the browser's: different units, with no fixed ratio. The report decides what the recording holds, the events decide what the browser said, and they meet in one cause without being subtracted. |
| The recording's streams against the event store's streams | A stream of the recording is a thread (workers included), a stream of the event store a process; the two do not map one to one. |
| `drain.records` and `drain.stream_ends` against `counters` | One record's own numbers, and `connection.records_received` is already compared with what the broker handled. |
| A manifest entry no event names | An artifact an analyzer wrote or one whose event was refused is still stored, so an entry nothing names is not a loss. |
| An artifact's byte size or SHA-256 in an event against the manifest's | The events that carry them are the receiver's acknowledgment of the same store the manifest holds; `verify=contents` hashes the blobs against the manifest. |
| The texts a `script_compiled` record leaves to the response body (retention 3) against the stored bodies | The digest is of V8's text. A body in another charset, or with a byte order mark, holds the script under another digest, so a digest that is not found does not say that the script is missing. The summary's `script_sources` counts them (`network_body_missing`) and the verdict does not. |
| Whether an armed JavaScript dispatch site that left no record ran | A context that compiled it and says nothing is named by the summary's `js_dispatch_sites_quiet` check ([quiet sites](native-js-dispatch-v1.md#quiet-sites)). It is not a loss, so it does not change the verdict. |
| Wall-clock times (the broker's against the browser's) | They are different clock domains (the browser's steady clock against the broker's time ticks), so a difference is not evidence of anything. |

A pair that stays out must not change a verdict by omission: where a number is
the only evidence of a kind of loss, it is compared, and where it cannot be, the
cause that depends on it is `unproven` and says so.

## What it cannot see

The verdict rests on the records above and states what is missing, not what is
true of the page. It reads a stream's loss from the browser's own end records,
so it can show only what those records and the store agree on:

- A record the browser never numbered, or loss inside the browser before its
  own counters, is invisible.
- Two instances of one process id (a pid that is reused within a session) are
  not told apart by anything the records hold, so the second reads as
  `duplicate_event_identity` and `span_overlap` and the session cannot be
  `complete`. The field that would tell them apart is an instance id in the end
  record, left to the browser lane.
- The category-mask allowance is a total: a record the broker turned away and a
  lost one cannot be told apart in a stream, so up to the mask's count of lost
  numbers can hide behind it. The verdict never subtracts more than the ledgers
  lack.
- A blob rewritten in place with the same size is found only by `verify=contents`
  or by the ten-minute re-read of a finished pass.
- A process that died without a browser to write its end record is
  `browser_end_missing`.
- A page that crashed is told from one that was closed only by a recording, and
  there only from one that was closed between two tasks. Without a recording
  both are `process_exit`.
- A connection the broker never accepted because the stop signal arrived
  first is not seen; the launcher stops the browser before the broker so the
  connection is normally made and drained long before.
- A browser that stays connected and silent past the broker's drain bound at a
  session end has its last records unread, named by `broker_drain_incomplete`.
  One that keeps running after a capture stop or at the deadline is a named
  exclusion: what it records afterwards is not part of the session.
- Artifact blobs are checked for presence and size on every read and for their
  contents only when `verify=contents` asks, so a blob of the right size and
  other bytes passes a plain read, and the qualifier says so.
- A power loss can still cost the last second of events that the broker had not
  synced; a broker that stops cleanly syncs them, and one that is killed is
  reported as killed.
- A complete recording is judged by the verifier's report, which checks
  conditions 1 to 4 of its contract and not the decoder (condition 5: it
  consumes every word and finds every function, module and blob). The verdict
  says so in its qualifier and does not decode the recording's streams. A
  recording whose files and manifest were both written again after the report,
  with the manifest's time put back, is not seen.
- A store changed in place and then appended to before the backend looks at it
  again is not indexed again at once: only a change of its first or last
  indexed 4 KiB is seen then, and a read of a line the change moved. The line
  counts above still are compared.
- Renderers of a browser context the session does not own have no ring and no
  record in the event timeline, so a recording cannot be shown to lack them or
  to have them. Only the browser's own pages are named
  (`recording_renderers_excluded`).
- A burned number cannot be shown to be a burned number, so the verdict is
  never complete when an end record names one (`unproven`, or `incomplete`
  with a loss beside it).
