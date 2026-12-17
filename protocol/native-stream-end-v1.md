# Native stream end v1

This is what the browser puts into each `capture_stream_end` record it writes
(event type 54), and how it comes to know the numbers. The record's layout, its
validator and the reader's ledger are in `protocol/capture-completeness-v1.md`
and `include/reb/capture_stream_end.hpp`; this document says only what each
native stream puts in the fields, why, and where the numbers are still short.

A stream is the records of one process, in the order that process numbered
them: one per page process, and the browser's own. A reader that sees only the
highest sequence number it received cannot tell a stream that ended complete
from one that lost its tail. The end record says how many numbers the stream
issued, so the tail can be counted.

## The record

Every end record is the browser's. It is written by the browser process, takes
the browser's next sequence number, and carries the browser's process id in the
envelope with runtime category, flags 0 and no initiator. The stream it ends is
named by `stream_process_id` in the payload: a page process's operating system
id, or the browser's own.

The session lets an end record through whatever its category mask and expiry
say. Like the broker, it treats the record as accounting for the session, not as
an observation: a stream that ends after the deadline still says so.

## Page process streams

The browser writes this record, never the page process, because a page process
that died cannot. It is written when the stream ends for any reason the
browser sees:

| `reason` | When |
| --- | --- |
| `clean_stop` (1) | the session stopped, the host was disabled, or a new configuration replaced the stream |
| `process_exit` (2) | the page process exited or crashed; the browser wrote the record from the queue's shared memory |
| `browser_shutdown` (4) | the browser quit, which stops the session first |

`session_expired` (3) and `stalled` (5) are not written by the native
transport: the session ends at its deadline through a normal stop, and a page
that waits for room is the complete-recording switch's, not this stream's.

| Field | Value |
| --- | --- |
| `first_sequence` | the first number the page process issued for this queue |
| `last_sequence` | one before the next number it would issue, read after the closing drain; `first_sequence - 1` for a stream that issued none |
| `queue_drops` | records a full or closed ring refused, plus slots a writer claimed and never published |
| `burned_sequences` | 0: the page process burns no number for anything that is not an event |
| `refused_events` | records the session turned away after they took a number (mask, expiry), counted by `NativeRefusalLedger`, reported once |

### Where the page's numbers come from

A page process numbers its records from one process-wide counter. The counter
tells the shared queue each number it issues (`NoteSequenceIssued`, a lock-free
maximum) and where the stream begins (`BeginSequences`), in the queue's header
padding: queue version 5, same size. The browser reads the two words at the end
of the stream, so a process that dies still leaves its last number behind, even
when that number's record never reached the ring.

Two small residuals remain, both bounded by one number per page thread: a thread
killed between taking a number and publishing it leaves that number out of the
range, and a thread that takes a number as the browser reads the words may not
be counted. Neither can hide more than the threads that were running.

### Closing the queue

The browser closes the queue (a bit in the enqueue position) before the final
drain. A writer that arrives after the close is refused and counted, so no
record is written into a mapping nobody reads. The live consumer keeps its old
behaviour, because a slot can be unpublished for a moment while its writer is
about to publish. Only after the close does the consumer recover the records
published behind a slot whose writer died, and count each slot it finds claimed
and never published as a drop of the renderer's own stream. A producer that may
still publish gets a bounded number of yields. A process that exited gets none.

### The gap marker

Drops are reported even when the last drain popped nothing: a full ring with a
stuck head slot pops nothing, and its refused pushes wake no one, so the host
reports them from the queue's counter on every pass and once more at the close.

The marker repeats the last retained sequence number of that page process's
stream, as `protocol/README.md` describes, because the backend reads a repeated
number as "something is missing here". It does not take a number of its own in
the page stream. If nothing of the stream was ever retained, there is no number
to repeat, and the marker takes the browser's own next number. A reader
counting `stored` as the events and gap rows in a range counts one gap marker
twice. The record's `queue_drops` is the figure to trust for how many records
were lost.

## The browser stream

The browser's own stream ends at a clean quit, when the writer has sent the ring
and the spill: `reason` is `browser_shutdown`, `first_sequence` is 1 (the browser
numbers from 1 for each session), and `last_sequence` is one before the end
record's own number.

`queue_drops` is the browser's own records the bounded spill refused. The spill
mixes every process's records and refuses past 1 GiB of chunks, so a stalled
broker cannot take the browser's memory with it. It reports all of those drops
as a gap, and the end record claims only the ones that were the browser's. The
pages' records it refused show as holes in their own streams.

## What is still short

- A record the Wasm guard dropped for a retired epoch or another session takes
  a number and is counted nowhere. It shows as a missing number.
- The broker judges expiry when a record arrives, not when it happened, and
  ends ingest for the session at its deadline. A record queued before the
  deadline and read after it is refused there. The overlay judges it by its
  own time with a grace of five seconds
  (`NativeProbeSession::IsExpiredAt`); the broker should do the same
  (`src/evidence/event_broker.cpp`, `services/event-broker/main.cpp`).
- Records pushed between the host's last read of the drop counter and the page's
  asynchronous disable are counted in memory nobody reads.
- Only a Brave build proves the shutdown hook, the thread restrictions at that
  point of the quit, and how many page processes are still alive when it runs.
  The overlay is checked against stand-ins for those boundaries, not against
  Chromium.
