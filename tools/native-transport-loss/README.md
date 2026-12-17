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
counts a later push. The run fails if no kill landed in the window within its
trial budget (`--trials`, `--cap`), because then it would not have exercised
the stuck slot.

The live consumer is unchanged: while the queue is open it still stops at an
unpublished slot, because there the slot may be published a moment later. The
check covers that state too.

`make sanitize` runs it under address and undefined behaviour sanitizers, and
again under the thread sanitizer.

## What it printed

One run on the development machine (numbers differ from run to run, as above):

| writer threads | kills | left a stuck slot | before: stranded, none counted | after: recovered, slots counted |
| --- | --- | --- | --- | --- |
| 2 | 80 | 54 | 517 (9.6 per kill, worst 433) | all of them, 58 slots counted, 0 silent |
| 4 | 80 | 62 | 245 (4.0 per kill, worst 63) | all of them, 75 slots counted, 0 silent |

`tools/native-probe-admission` and `apps/reb-event-demo` check the other half of
the contract on the same queue: the numbers a page process issues reach the
queue's sequence words, and the words never move backwards.

