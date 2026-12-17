# Native stream end v1

This is what the browser puts into each `capture_stream_end` record it writes
(event type 54), and how it comes to know the numbers. The record's layout, its
validator, its fixed byte vectors and the reader's ledger are in
`protocol/capture-completeness-v1.md`, `protocol/capture-stream-end-v1.vectors.json`
and `include/reb/capture_stream_end.hpp`; this document says only what each
native stream puts in the fields, why, and where the numbers are still short.

A stream is the records of one process, in the order that process numbered
them: one per page process, and the browser's own. A reader that sees only the
highest sequence number it received cannot tell a stream that ended complete
from one that lost its tail. The end record says how many numbers the stream
issued, so the tail can be counted, and what became of each number, so the
ledger closes:

```text
issued = last_sequence - first_sequence + 1
issued = stored + queue_drops + burned_sequences + refused_events + unpublished_events
```

## The record

Every end record is the browser's. It is written by the browser process, takes
the browser's next sequence number, and carries the browser's process id in the
envelope with runtime category, flags 0 and no initiator. The stream it ends is
named by `stream_process_id` in the payload: a page process's operating system
id, or the browser's own. A page's end record is carried in the browser's
stream and is one of the browser's own stored events there.

The session lets an end record through whatever its category mask and expiry
say. Like the broker, it treats the record as accounting for the session, not as
an observation: a stream that ends after the deadline still says so.

`burned_sequences` is 0 in every record this browser writes. A number is taken
only for a record that is then offered to the stream, and the reader reads any
number above 0 as unproven. The browser stream's end record reports a number
that no record explains as burned, because that is what it is; in normal
operation there is none.

## Page process streams

### Where the page's numbers come from

A page process numbers its records from one counter that lives in the queue's
own shared memory (`NativeSequenceCounter`, `NativeProbeQueue`, queue version
5). The counter and the counts next to it sit in the queue header, and the
browser reads them after the page process is gone, so a process killed at any
instruction leaves its last number behind, exact:

| Word | Written by | Meaning |
| --- | --- | --- |
| `first_sequence` | page, once | the first number this queue's stream could issue (0: no producer began) |
| `next_sequence` | page, every number | the next number to issue; the top bit means numbering ended |
| `dropped_numbers` | page | numbers whose record a full or closed ring refused |
| `refused_numbers` | page | numbers whose record the session's admission turned away before the ring |
| `mojo_numbers` | page | numbers about to leave over the Mojo pipe instead of the ring |

A number is taken with one compare-and-swap on `next_sequence`, so a taker
never skips a number and a stalled thread cannot hold the counter. A taker gets
0 when numbering has ended; a record with number 0 is in no stream and is not
emitted. Numbering ends when the browser closes the queue (`Close` sets the top
bit first), when the page replaces the queue with a new one (the new queue's
stream continues at the next number: a queue that replaces another starts a new
span), and when the page disables capture. The next configuration continues
where the numbering stood.

Every place that takes a number is followed by one of these ends for it: the
record is pushed to the ring (and is stored), the ring refuses it
(`dropped_numbers`, counted by `TryPush` itself), admission turns it away
(`refused_numbers`, counted by the transport's `EmitEvent` and the sink's
`EmitStatus`), or it is sent over Mojo (`mojo_numbers`, counted before the
send). The 33 places that call `next_sequence_.fetch_add` each take one number
for a record they then offer to `EmitStatus` or an emitter; a Wasm or guest
capture the transport refuses is turned into a gap record under the number it
took (`FillSequenceGap`). No path takes a number it does not use.

### What the browser writes

The browser writes this record, never the page process, because a page process
that died cannot. It is written when the stream ends for any reason the
browser sees:

| `reason` | When |
| --- | --- |
| `clean_stop` (1) | the session stopped or the host was disabled |
| `process_exit` (2) | the page process exited or crashed; the browser wrote the record from the queue's shared memory |
| `browser_shutdown` (4) | the browser quit, which stops the session first |
| `reconfigured` (6) | a new configuration replaced the queue; the counts are final, the stream goes on in a new span |

`session_expired` (3) and `stalled` (5) are not written by the native
transport: the session ends at its deadline through a normal stop, and a page
that waits for room is the complete-recording switch's, not this stream's.

The browser closes the queue (retiring the number word and setting a bit in the
enqueue position) before the final drain. A writer that arrives after the close
is refused and counted, so no record is written into a mapping nobody reads.
The live consumer keeps its old behaviour, because a slot can be unpublished for
a moment while its writer is about to publish. Only after the close does the
consumer recover the records published behind a slot whose writer died, and it
counts each slot it finds claimed and never published. A producer that may
still publish gets a bounded number of yields; a process that exited gets none.

| Field | Value |
| --- | --- |
| `first_sequence` | the lowest of the number the page began with and the lowest it sent |
| `last_sequence` | the higher of one before the page's next number and the highest number the browser received; `first_sequence - 1` for a stream that issued none |
| `queue_drops` | numbers the ring refused (a full or closed ring), as the page counted them |
| `refused_events` | numbers admission turned away (the page's count), plus records the host leaves out on purpose (extension and no-page worker requests), plus records the session refused for this process, counted by `NativeRefusalLedger` |
| `unpublished_events` | every number issued that was neither handed over nor counted above: a slot claimed and never written, a process killed between taking a number and offering the record, a Mojo send that never arrived |

Numbers handed over are the records the browser popped, plus the Mojo records it
received, up to what the page said it sent. The browser counts what it
received, and believes the smaller of the two, because the page counts a send
before it makes it.

### A page's words are claims

Every word in the queue header is written by a page process, so the browser
treats each as a claim and counts what it saw itself: the records it popped,
the records it received over Mojo, the records it left out, the records the
session refused, and the lowest and highest number it saw. The claims are cut
in order so that their sum never exceeds the numbers issued, and the remainder
is `unpublished_events`. A wrong word therefore reads as incomplete: a counter
that is too high turns numbers into unpublished events, a drop count that is too
high is cut to what is left, and a counter that is too low is widened to the
numbers the browser saw. Nothing a page writes makes a stream read complete that
lost a record behind a number the browser saw.

A page process that lowers its own counter can still hide a tail it never
published: a record the browser never saw above the highest number it received
is indistinguishable from a number that was never issued. That is a page process
withholding evidence, which nothing in the browser can see; it is the same
trust boundary as a page that simply does not emit.

### The gap marker

Drops are reported even when the last drain popped nothing: a full ring with a
stuck head slot pops nothing, and its refused pushes wake no one, so the host
reports them from the queue's counters on every pass and once more at the close.

The marker repeats the last retained sequence number of that page process's
stream, as `protocol/README.md` describes, because the backend reads a repeated
number as "something is missing here". It does not take a number of its own in
the page stream. If nothing of the stream was ever retained, there is no number
to repeat, and the marker takes the browser's own next number. The reader counts
a marker that repeats a stored number once. The end record's `queue_drops` and
`unpublished_events` are the figures to trust for how many records were lost.

## The browser stream

The browser's own stream ends with one record, never two, since two records with
the same first number would be overlapping spans:

- when the session stops (for any reason), after every other record the session
  wrote, including the page processes' end records, `StopSession` writes it
  through the ring and the spill like every other record; and
- when the browser quits, `StopSession` leaves it out and the writer sends it
  last, directly on the socket, after the ring and the spill are empty and the
  spill's drops have been reported. Its counts are final: no later record can
  change them. A session that was already stopped has written it, and the
  writer does not write another.

`reason` is the stop's reason, `first_sequence` is 1 (the browser numbers from 1
for each session), and `last_sequence` is one before the end record's own
number. `queue_drops` is the browser's own records the bounded spill refused.
The spill mixes every process's records and refuses past 1 GiB of chunks, so a
stalled broker cannot take the browser's memory with it. It reports all of those
drops as a gap, and the end record claims only the ones that were the browser's;
the pages' records it refused show as holes in their own streams.

`BrowserStreamEndCounts` closes the browser's ledger: every number from 1 up to
the record's own was a record the browser sent (and the transport then dropped
some), or turned away at admission. What no record explains is reported as
`burned_sequences`, truthfully, so a path that ever took a number it did not use
is visible and not hidden.

## Emission order and time at a quit

At a clean quit (`NativeProbeSocketClient::FlushAtQuit`, patch
`0025-flush-native-capture-at-quit.patch`, last statement of
`ChromeBrowserMainParts::PreShutdown`):

1. every host closes its queue and drains it, and writes its page process's end
   record (`browser_shutdown`) into the ring; in-flight artifact work is failed
   with a reason;
2. the writer sends the ring and the spill, reports the spill's drops, and sends
   the browser stream's end record last, then closes its end of the socket so
   the broker reads to the end of the stream;
3. the main thread waits, polling, for the writer to finish and for the artifact
   writer to drain.

The wait is bounded by one deadline of three seconds, shared by the writer and
the artifact drain. Step 1 adds up to 256 yields per slot a live page process
left claimed and unpublished (a few microseconds each, none for a process that
has exited) and is otherwise one pass over each queue. If the deadline passes
the part gives up and the loss is written to stderr
(`REB_TRANSPORT_LOSS`), and no end record is claimed that was not sent.

## What is still short

- A page process that makes a record after the browser closed its queue (the
  session stopped) takes 0 from the retired word and the record is in no stream.
  These records happened after the session ended, between the browser's close
  and the page's own disable, one message round trip; nothing issued a number
  for them, so no ledger can count them. A reconfiguration has no such window:
  the page itself ends the old queue's numbering and begins the new one's in
  one step.
- A record whose configuration ended after it took its number is counted as
  turned away in whichever queue is bound then, which can be the next span's.
  Both spans read as loss, never as complete.
- A repeated guest marker sent over Mojo counts once too often in what the
  browser received, which can hide one number when another send of that
  configuration was lost.
- The host leaves out records on purpose (extension and no-page worker requests)
  and counts them as `refused_events`, which the reader reads as loss. The record
  has no field for numbers excluded on purpose.
- The broker judges expiry when a record arrives, not when it happened, and
  ends ingest for the session at its deadline. A record queued before the
  deadline and read after it is refused there. The overlay judges it by its
  own time with a grace of five seconds
  (`NativeProbeSession::IsExpiredAt`); the broker should do the same
  (`src/evidence/event_broker.cpp`, `services/event-broker/main.cpp`).
- Only a Brave build proves the shutdown hook, the thread restrictions at that
  point of the quit, and how many page processes are still alive when it runs.
  The overlay is checked against stand-ins for those boundaries, not against
  Chromium.
