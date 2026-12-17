# Native transport loss check

`make native-transport-loss-check` kills a process that writes into the real
renderer queue (`NativeProbeQueue`, the overlay's own header) and proves that
no published record is lost without a count.

The child process stands in for a renderer: 2 and then 4 producer threads push
records into a shared mapping flat out. The parent stands in for the browser.
It drains the way the live consumer does, kills the child at a seeded
pseudo-random moment, and drains what is left twice on the same queue:

- **before**: `TryPop` only, which is what `FinishAfterExit` did. A slot that a
  producer claimed and never published (it died between its claim and its
  publish) stops `TryPop` for good, so every record published behind that slot
  stays stranded and nothing counts it.
- **after**: `Close()`, then `TryPopClosed` and `SkipUnpublished`, which is what
  `NativeProbeHost` does. Every published record is recovered and each slot
  that was claimed and never published is counted.

How often a kill lands in the claim to publish window, and how many records
were published behind the slot by then, depends on scheduling, so the printed
counts differ from run to run. The assertions do not: popped plus unpublished
equals everything claimed, each writer's records arrive in order and intact, at
most one slot per writer thread is unpublished, and a closed queue refuses and
counts a later push. The random kills keep going (`--trials`, `--cap`) until
some of them land in the claim to publish window; if none does the run says so
and carries on, because the every-step half below kills a writer with a slot
claimed and unpublished on purpose, every run, and whether a random kill lands
there depends on the scheduler and the machine.

The writers take their numbers the way a page process does, from the queue's
own sequence word (`NativeSequenceCounter`, one `fetch_add` a take), and count
each record a full ring refuses and each one admission turns away. After every
kill the parent closes the queue, takes the stream's final number from what
`Close()` returns (a take refused after the close still moves the word, so only
that number is exact), builds the stream's end record figures from the shared
words with the overlay's own `RendererStreamEndCounts` and requires the ledger
to close exactly:

```text
issued = stored + queue_drops + refused_events + unpublished_events
```

A number the dead process took and never offered to the ring is
`unpublished_events`, so nothing is unaccounted for whatever instruction the
kill landed on.

`every step` is the deterministic half: a child kills itself with SIGKILL at
each named step of taking a number, writing and publishing (before taking a
number, after taking one, after claiming its slot, after publishing it, after
counting a drop, after counting a refusal, after claiming a Mojo send, after the
send), and the parent requires the exact figures that step must leave
(`stored`, drops, refused, Mojo, unpublished) as well as the identity.

The live consumer is unchanged: while the queue is open it still stops at an
unpublished slot, because there the slot may be published a moment later. The
check covers that state too.

`make sanitize` runs it under address and undefined behaviour sanitizers, and
again under the thread sanitizer.

## What it printed

One run on the development machine while about fifty other builds were running
(numbers differ from run to run, as above):

| writer threads | kills | left a stuck slot | before: stranded, none counted | after: recovered, slots counted |
| --- | --- | --- | --- | --- |
| 2 | 80 | 13 | 25 (1.9 per such kill, worst 6) | all of them, 14 slots counted as unpublished, 0 silent |
| 4 | 80 | 22 | 63 (2.9 per such kill, worst 8) | all of them, 28 slots counted as unpublished, 0 silent |

Over those runs 9.6 and 6.6 million numbers were issued; every one that was not
stored was a counted drop (5,508 and 2,872), a counted refusal (744,424 and
490,831) or an unpublished number (98 and 221, at most one per writer thread in
a kill), and none was unaccounted for.

`tools/native-probe-admission` and `apps/reb-event-demo` check the other half of
the contract on the same queue: the numbers a page process issues come from the
queue's sequence word, a number is never taken twice, and numbering ends when
the queue is closed or replaced.
