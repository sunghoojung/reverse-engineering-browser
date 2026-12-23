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
         + excluded_events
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
6). The counter and the counts next to it sit in the queue header, and the
browser reads them after the page process is gone, so a process killed at any
instruction leaves its last number behind:

| Word | Written by | Meaning |
| --- | --- | --- |
| `first_sequence` | page, once | the first number this queue's stream could issue (0: no producer began) |
| `next_sequence` | page, every number; browser, once | the next number to issue, in the low 62 bits; bit 62 is "not begun", bit 63 is "numbering ended" |
| `dropped_numbers` | page | numbers whose record a full or closed ring refused |
| `refused_numbers` | page | numbers whose record the session's admission turned away before the ring |
| `mojo_numbers` | page | numbers about to leave over the Mojo pipe instead of the ring |
| `held` | page, whenever it begins or stops to hold something | not a number: one bit for each kind of thing the page still holds for a later record ([below](#the-last-counts)) |
| `closed_takes` | page | records a retired queue refused a number (below) |
| `start_hint` | browser, before it shares the queue | the number the stream's next span starts at |

A number is taken with one `fetch_add` on `next_sequence`: wait-free, no retry
loop in the page, and a stalled thread cannot hold the counter. A take whose
result has the "not begun" or "ended" bit set is refused: it returns 0 and the
record is in no stream and is not emitted. A refused take has still added to
the word, so after numbering ended the word keeps growing and is never read for
the number the stream ended at. That number is the value the `fetch_or` that set
the "ended" bit returned, which only the browser's `Close()` can read exactly
(it returns it; the host keeps it as `closed_next_`). The bit is set when the
browser closes the queue, when the page replaces the queue with a new one (the
page's own `Bind`), and when the page disables capture; the next configuration
continues where the numbering stood.

**The interval between two spans.** When the browser replaces a queue (a new
configuration), the old queue is closed first and the page takes its new queue
a message round trip later. Every record the page makes in between finds the old
word ended, is refused a number, and is counted in the old queue's
`closed_takes`: it is in no span, and there is no number to put in a ledger. The
browser holds the old mapping after a reconfiguration, and once the page has
bound the new queue (`first_sequence` is set) it reports the old queue's
`closed_takes` once as a gap in the stream, and lets the mapping go. A stream
that went no further (the session stopped, or the process exited) has nothing
after that interval, and these records are outside the session. The page's
`Bind` cannot read the number the old span ended at from the word the browser
ended (refused takes moved it), so the browser writes it into the new queue's
`start_hint` before it shares it, and the new span starts at the larger of that
hint and what the page itself last knew.

Every place that takes a number is followed by one of these ends for it: the
record is pushed to the ring (and is stored), the ring refuses it
(`dropped_numbers`, counted by `TryPush` itself), admission turns it away
(`refused_numbers`, counted by the transport's `EmitEvent` and the sink's
`EmitStatus`), or it is sent over Mojo (`mojo_numbers`, counted before the
send). The 33 places that call `next_sequence_.fetch_add` each take one number
for a record they then offer to `EmitStatus` or an emitter; a Wasm or guest
capture the transport refuses is turned into a gap record under the number it
took (`FillSequenceGap`). The six Mojo emit paths (Wasm dispatch, indirect and
execution records, the guest dispatch and invocation records, the guest host
record and the renderer target) send nothing for a record whose number is 0.
No path takes a number it does not use.

### What the browser writes

The browser writes this record, never the page process, because a page process
that died cannot. It is written when the stream ends for any reason the
browser sees:

| `reason` | When |
| --- | --- |
| `clean_stop` (1) | the session stopped or the host was disabled |
| `process_exit` (2) | the page process ended: its tab was closed, its page left for another site, or it crashed; the browser wrote the record from the queue's shared memory |
| `session_expired` (3) | the session's own deadline passed: a timer the browser sets when the session starts stops the session at its deadline, which ends every open stream with this reason, before the broker stops reading (below) |
| `browser_shutdown` (4) | the browser quit, which stops the session first |
| `reconfigured` (6) | a new configuration replaced the queue; the counts are final, the stream goes on in a new span |

`stalled` (5) is not written by the native transport: a page that waits for room
is the complete-recording switch's, not this stream's.

**The deadline.** The broker waits up to five seconds past a session's deadline
for the first end record and then 250 ms of silence
(`SessionPolicy::kExpiryAllowanceNs`), and a stream without its end record reads
at best `complete_with_named_exclusions`. The browser therefore ends its
streams itself: `NativeProbeSession::StartSession` posts one delayed task
(`NativeSessionExpiryDelayNs`, which refuses a deadline already past or more
than ten years away) to the browser sequence, and when it runs it stops the
session with reason `session_expired`, the same stop a quit or a disable makes.
Each host closes its queue and drains it, each page stream gets its end record,
and the browser's own stream's end record comes last. The task names the
session it was made for, and a session that was replaced or ended before it ran
is left alone.

The browser closes the queue (retiring the number word and setting a bit in the
enqueue position) before the final drain. A writer that arrives after the close
is refused and counted, so no record is written into a mapping nobody reads.
The live consumer keeps its old behaviour, because a slot can be unpublished for
a moment while its writer is about to publish. Only after the close does the
consumer recover the records published behind a slot whose writer died, and it
counts each slot it finds claimed and never published. A producer that may
still publish gets a bounded number of yields (256 a slot, 4,096 for the whole
drain); a process that exited gets none. The drain looks at one ring's worth of
slots at most, whatever the page says it claimed.

| Field | Value |
| --- | --- |
| `first_sequence` | the lowest of the number the page began with (as the browser read it on any drain pass and at the close) and the lowest it sent |
| `last_sequence` | the higher of one before the number the close returned, one before the highest `next_sequence` the browser read on any drain pass, and the highest number the browser received; `first_sequence - 1` for a stream that issued none; never above 2^62 - 1 |
| `queue_drops` | numbers the ring refused (a full or closed ring), as the page counted them |
| `refused_events` | numbers admission turned away (the page's count), plus records popped that named another process, plus records the session refused for this process, counted by `NativeRefusalLedger`, plus whatever `excluded_events` has no room for |
| `excluded_events` | records the browser left out on purpose (extension and no-page worker requests), as the browser counted them as it popped them; 32 bits, and above 2^32 - 1 the rest is `refused_events` |
| `unpublished_events` | every number issued that was neither handed over nor counted above: a slot claimed and never written, a process killed between taking a number and offering the record, a Mojo send that never arrived |

A record left out on purpose is a record the browser chose not to store, which
is not a loss, but the reader accepts it only beside a `capture_exclusion`
record for the same process that says why: the host writes that record with the
process id it writes in this record (`StreamProcessId`: the renderer's own id,
or the id its records carry), so the two always name one process.

Numbers handed over are the records the browser popped, plus the Mojo records it
received, up to what the page said it sent. The browser counts what it
received, and believes the smaller of the two, because the page counts a send
before it makes it.

### A page's words are claims

Every word in the queue header and every record in its slots is written by a
page process, so the browser treats each as a claim and counts what it saw
itself: the records it popped, the records it received over Mojo, the records it
left out, the records that named another process, the records the session
refused, and the lowest and highest number it saw. The claims are cut in order
so that their sum never exceeds the numbers issued, and the remainder is
`unpublished_events`. A wrong word therefore reads as incomplete: a counter
that is too high turns numbers into unpublished events, a drop count that is too
high is cut to what is left, and a counter that is too low is widened to the
numbers the browser saw. Nothing a page writes makes a stream read complete that
lost a record behind a number the browser saw.

A record popped from a page's queue that names another process is refused, not
stored, and counted in `refused_events` of the stream it was popped from: a page
cannot fill a hole in the browser's stream or in another renderer's, and a
number it writes in another process's name does not widen its own span.

A page process that lowers its own counter can still hide a tail it never
published: a record the browser never saw above the highest number it received
is indistinguishable from a number that was never issued. That is a page process
withholding evidence, which nothing in the browser can see; it is the same
trust boundary as a page that simply does not emit. What the browser does see,
it keeps: it reads `first_sequence` and `next_sequence` on every drain pass and
keeps its own lowest and highest reading, so a page that lowers or clears them
after a pass loses only the numbers it issued since that pass.

### What the browser reads from the shared queue

No value a page writes decides how long the browser loops, and none makes a real
loss read as no loss. Every value the browser reads from the mapping, with the
bound each has, whatever the page writes and whenever it changes it between two
reads:

| Value | Read | What a page can make it | Bound |
| --- | --- | --- | --- |
| `magic`, `version`, `record_size`, `capacity` | once, when the browser makes the queue, before it shares it | anything afterwards | never read again: the capacity is a constant of the code |
| `enqueue_position` and its closed bit | the closing drain, once for the size of the backlog and on every closed pop | any 63-bit position; the closed bit set or cleared | the backlog is read once and cut to one ring (8,192 slots); the drain's own counter, not this word, ends the drain; a cleared bit ends the drain at once and the numbers it did not reach are counted by the ledger as unpublished; slots beyond the ring are a gap marker of that weight in the page's own stream |
| `dequeue_position` | every pop | any value, so slots already consumed read again | every pop or skip, live or closing, spends the browser's own budget (one ring's worth after a close; 16,384 pops a call before it, then the rest runs in a task of its own); a slot is popped only if its own sequence word says it is published |
| a slot's `sequence` | every pop | published forever, or never | an unpublished slot costs at most 256 yields, and one closing drain makes at most 4,096 yields in all, after which an unpublished slot is skipped at once and counted; a live pop of a slot the page keeps republishing is the pop limit above |
| a slot's `event` | copied whole on a pop | any bytes | validated by the emit path like any record; `process_id` must be the stream's process (else refused and counted); `sequence_number` 0 or any value: only numbers of the stream's own records count towards its lowest and highest, and the end is cut to 2^62 - 1 |
| `first_sequence` | every drain pass and the close | anything, at any time | the browser keeps its own lowest non-zero reading; 0 is ignored; the value is cut to 1 .. 2^62 - 1 |
| `next_sequence` (low 62 bits) | every drain pass while the "ended" bit is clear | anything, at any time | the browser keeps its own highest reading; the value read after the "ended" bit is set is not used (refused takes move it); the exact end is the number `Close()` returned; every value is cut to 2^62 - 1 |
| `dropped_numbers`, `refused_numbers`, `mojo_numbers` | once, at the end | any 64-bit value | each cut to the numbers still unexplained after the records the browser saw, in that order; the Mojo count is also cut to the Mojo records the browser received |
| `dropped` (the weight of refused records) | every pass | any 64-bit value | saturating; reported as one gap whose weight is the increase; a gap marker is a count in text of at most 20 digits |
| `excluded[class]` counts | every pass | any value | each increase is one `capture_exclusion` record carrying the count the page claims; the end record's `excluded_events` is the browser's own count of the records it popped and left out, not this word |
| `notification_pending` | every pass | set or cleared | a cleared flag is re-checked against the queue's emptiness after the clear; a page that never wakes the browser has its records read at the next pass or at the close |
| `held` | before a page process is asked for its last counts, every 250 µs while the browser waits for them, and once after the closing drain | any value, at any time | a set bit costs one bounded wait and, at the end, one named gap for each of the three kinds; a cleared bit ends the page's own counts early, which is the withholding below |
| `closed_takes` | once, when the page binds the next queue or at the final disable | any 64-bit value | reported once as one gap in the page's own stream; read from a mapping the browser kept, after the stream's end record |
| `start_hint` | never (written by the browser) | anything | the page reads it and takes the larger of it and its own last number, cut to 2^62 - 1 |

What a page can still do is withhold: numbers it issued since the last drain
pass that it then lowers and never publishes, and records it never makes. That
is what the paragraph above says, and nothing in the browser can see it.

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

## The last counts

Some things wait in the page process for a later record of the same page:

| What is held | Until |
| --- | --- |
| executions a paced Wasm window omitted | the window is over and the page runs Wasm again ([the last window](native-wasm-dispatch-v1.md#the-last-window)) |
| VM dispatch samples over the budget of 16 | the renderer writes any other record ([VM workspace](vm-opcode-workspace-v2.md)) |
| JavaScript invocation gaps that a full ring refused | the next start or settle record of an armed site ([loss](native-js-invocation-v1.md#renderer-admission-and-loss)) |
| cookie reads since the last record of their key | the key's next power-of-two read ([script cookie access](native-network-v3.md#script-cookie-access)) |
| any other reason that is given once, and the omitted count of a closed Wasm window, that a full ring refused | the ring takes another record of the page process, of any kind |

A page that is idle, or inside a loop that makes no such record, never writes
them. Through v0.6.1 they were then lost at the end of the capture, because the
browser closes the queue before the page process hears of the end. Now they are
written before that, by the page process's IO thread, so a page that never
leaves its loop does not delay them. Taking them blocks no thread: the counts
are atomics, the held gaps a lock-free stack, and the held reasons a table of
1,024 places that each belong to one thread at a time. The cookie reads are
behind a lock that a page thread takes for each read, so the IO thread only
tries it and never waits for it.

The last row is about a reason that is given once per thread, window, session or
site, such as
`native_js_dispatch_site_<n>_compiled_before_arming`,
`native_wasm_dispatch_budget_incomplete` or `compiled_script_source_backlog`.
Its thread can end before the ring has room, so the refused record is kept whole,
with the thread, frame and time it was made with, and only takes a new number
when it is written. If all 1,024 places are taken, the reason is given again at
its next occasion instead, as every one was before.

**What is held is said.** The page process keeps one bit for each kind in the
`held` word of the queue's header: cookie reads, step counts (the first two rows
of the table) and reasons (the rest). A thread that begins to hold something
sets the bit, and whoever writes the last of it clears the bit after the record
is in the ring. The change is read again after it is made, so the word is right
whatever threads hold and write at once. Once numbering has ended, or the time
limit has passed, the word stays as it is: nothing after that is part of the
stream, and a count that the ended stream refused stays said. So the word tells
the browser two things: whether it has to ask before it ends a page process, and
what went with one that is gone.

**A stream that ends while its page process runs.** The browser asks first,
while the queue is open, when

- the capture is stopped by hand (SIGTERM, a quit, a stop of the session), for
  every page process together and at most 250 ms in all; and
- it is about to end one page process: a closed tab, a page left for another
  site, a quit from the menu, Ctrl-C, the last window closed. Chromium calls
  `RenderProcessWillEnd` for that (patch
  `0082-say-when-a-page-process-is-about-to-end.patch`), before
  `RenderProcessHostImpl::FastShutdown` terminates the process and before
  `Cleanup` lets go of one that has run its unload handlers. The wait is at
  most 100 ms for one process and 250 ms in one second for all of them
  (`NativeEndingWait`), because closing a window or quitting ends many, one
  after the other, on the browser's main thread. A quit that the user cancels in
  a page's own prompt never gets here: Chromium asks every page before it closes
  the first one.

A page process whose `held` word is 0 is not asked and costs nothing but that
one read. For the others:

1. Every page process asks `NativeProbeHost.AwaitStreamEnd` once per
   configuration, from its IO thread, which is where the answer comes back to.
   It asks whatever it captures, because a full ring can refuse a reason of any
   category.
2. The browser answers with `write_counts` true. The page process ends its
   dispatch sampling and its paced Wasm sampling at once: a step after that is
   neither kept nor counted. If it holds step counts it waits 10 ms, until no
   thread still adds to them. Then it writes everything it holds. If a full ring
   refuses a record, another thread is still writing what is held, or a page
   thread has the cookie table, it tries again every 10 ms. When only cookie
   reads are left it takes its last look at them: cookie calls are recorded
   until no read is left that no record counts, and not after that. From then on
   a thread that reads writes the remainders itself, so a page that reads without
   a pause ends too.
3. The browser keeps the queue drained until `held` is 0 or its time is up, and
   closes the queue. It looks every 250 µs.

A page process that answers needs about a millisecond, or 11 to 12 ms when it
holds step counts.

A configuration that ends in any other way is answered with `write_counts`
false, which changes nothing in the page process.

**The time limit.** Nothing is admitted after it, so the page process writes the
counts before, on a timer of its own. Dispatch sampling and paced Wasm sampling
stop 250 ms before the limit, or halfway through what is left of a shorter
configuration. The counts are written 10 ms later, and what is held anew every
10 ms and a last time 2 ms before the limit. Calls, cookie reads, and the Wasm
records of a session that keeps every one, are recorded up to the limit. A
configuration without a limit needs no timer.

**What is lost is named.** After the closing drain the browser reads `held` a
last time. Whatever closed the queue - a page process that crashed or was
killed, one that did not answer in time, a new configuration, the time limit -
each bit that is still set is one gap in the page's own stream, before its end
record (or in the browser's, as for [the gap marker](#the-gap-marker), when
nothing of the page's was ever retained):

| Gap | Category | What went with the process |
| --- | --- | --- |
| `native_script_cookie_reads_unwritten` | `network` | reads of cookies since the last record of their key |
| `native_vm_step_counts_unwritten` | `vm` | the number of steps a Wasm window or the dispatch budget left out |
| `native_gap_reasons_unwritten` | `vm` | at least one reason of any category, or omitted count of a closed Wasm window, that a full ring had refused |

The capture verdict counts each of them as a loss (`named_gap`). None of them
says how many: that number was in the process. If the session leaves out the
gap's category it has another one the session keeps. A page process that ended
with nothing held has no such gap, however it ended. Through v0.6.1 nothing said
that these counts were gone. The bit is cleared after the record is in the ring,
so a process that ends between the two has the gap although its count is stored.

What can still be lost:

- everything a page process holds when it crashes, is killed, or does not answer
  within the bounds above. It is named. SIGTERM or SIGHUP to a whole process
  group, as from a terminal window that is closed, kills the page processes
  itself, beside the browser;
- what is held when a new configuration replaces the queue, because the old
  queue is closed first. It is named, and a dispatch count that its queue no
  longer took is not added to the next session's count;
- the cookie reads of the last 2 ms before the time limit. They are named;
- a step that a thread of the page counts more than 10 ms after its sampling
  ended, because it did not run in that time. Its count is one instruction, and
  nothing says so;
- more than one second's 250 ms of page processes that end at once and all hold
  step counts, which is about twenty. The rest are not waited for, and named.

A record that a full ring refused is in the ring's drop count (`queue_drops`)
either way: only its reason can be lost. Each try that finds the ring full again
takes a number and adds one to that count, although nothing more is lost. A
dispatch count that itself meets a full ring is in that drop count too, with its
full weight, and is not tried again.

A held JavaScript invocation gap has frame 0 and the id of the thread that wrote
it, which here is the IO thread. A cookie read names the thread of the key's
latest read, and any other held record keeps its own thread, frame and time.

## Emission order and time at a quit and at a deadline

At the session's deadline the timer (above) stops the session before the broker
stops reading: every host closes its queue and drains it, each page stream's end
record (`session_expired`) goes into the ring, and the browser's own end record
follows last, all through the ring and the spill like any other record. The
timer is a task on the browser sequence, so it runs after whatever that
sequence was doing, and the broker's grace after the deadline (five seconds,
then 250 ms of silence) is what it has.

At a clean quit (`NativeProbeSocketClient::FlushAtQuit`, patch
`0025-flush-native-capture-at-quit.patch`, last statement of
`ChromeBrowserMainParts::PreShutdown`) or at a SIGTERM, which is how a live
session is stopped by hand (patch
`0031-end-the-capture-before-the-page-processes.patch`, before Chromium ends any
page process):

1. every page process that still holds something is asked for
   [the last counts](#the-last-counts), and the main thread waits, polling and
   draining, until each has queued them, for at most 250 ms. A quit from the
   menu, Ctrl-C and the last window closed end the page processes before this,
   and each was asked then;
2. every host closes its queue and drains it, and writes its page process's end
   record (`browser_shutdown`) into the ring; in-flight artifact work is failed
   with a reason;
3. the writer sends the ring and the spill, reports the spill's drops, and sends
   the browser stream's end record last, then closes its end of the socket so
   the broker reads to the end of the stream;
4. the main thread waits, polling, for the writer to finish and for the artifact
   writer to drain.

The wait is bounded by one deadline of three seconds, shared by the writer and
the artifact drain, and step 1 is part of it. Step 2 adds up to 256 yields per slot a live page process
left claimed and unpublished (a few microseconds each, none for a process that
has exited) and is otherwise one pass over each queue. If the deadline passes
the part gives up and the loss is written to stderr
(`REB_TRANSPORT_LOSS`), and no end record is claimed that was not sent.

A lost broker connection writes the same line. `lost` is the sum of `ring`,
`spill`, `in_flight`, `after_close` and `unreported_drops`. `reported_drops` is
what the spill refused and the broker was already told of, and `gap_records`
the gap records, counted in `sent`, that told it. So
`sent - gap_records + reported_drops + lost` is every record offered. After a
quit that gave up, `sent` is `unknown`.

## What is still short

- A page process that makes a record after the browser closed its queue takes 0
  from the ended word and the record is in no stream. For a stop or an exit
  these records happened after the session ended, one message round trip before
  the page's own disable; nothing issued a number for them. At a
  reconfiguration the interval before the page binds the new queue is not
  numbered either (the browser closes the old queue first), and the page has no
  way to end the old numbering and begin the new one in one step: those records
  are counted in the old queue's `closed_takes` and reported as one gap after
  the new span begins. They are counted, not numbered, so they appear as a gap
  weight and not in a ledger.
- A record whose configuration ended after it took its number is counted as
  turned away in whichever queue is bound then, which can be the next span's.
  Both spans read as loss, never as complete.
- A repeated guest marker sent over Mojo counts once too often in what the
  browser received, which can hide one number when another send of that
  configuration was lost.
- The host leaves out records on purpose (extension and no-page worker requests)
  and counts them in `excluded_events`, which the reader accepts only beside a
  `capture_exclusion` record for the same process. A stream that left out more
  than 2^32 - 1 has the rest in `refused_events`, which the reader reads as
  loss.
- A hostile page can withhold evidence: numbers it issued since the last drain
  pass that it lowers and never publishes. It cannot extend how long the browser
  loops or make a record it published read as lost.
- Expiry is judged by a record's own time, with a grace of five seconds, in
  the overlay (`NativeProbeSession::IsExpiredAt`) and in the broker
  (`SessionPolicy::IsExpiredRecord`), so a record queued before the deadline
  and read after it is kept. A record made more than five seconds past the
  deadline is refused by both and counted.
- Only a Brave build proves the shutdown hook, the thread restrictions at that
  point of the quit, how many page processes are still alive when it runs, and
  that the deadline task runs on the browser sequence in time. The overlay is
  checked against stand-ins for those boundaries, not against Chromium.
