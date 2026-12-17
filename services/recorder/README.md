# Recorder

The recorder carries a complete recording's streams from page threads to disk.
It exists only in a session started with `complete_recording`
(`REB_COMPLETE_RECORDING=1`, off by default) and is for owned or explicitly
authorized targets ([SAFETY.md](../../SAFETY.md)). The stream, the ring and the
stored files are defined in the
[native recording stream contract](../../protocol/native-recording-stream-v1.md);
this page says how the service keeps that contract.

```text
page thread -> ring file (shared mapping) -> recorder drain -> chunk files + manifest
```

The ring file is the only thing a page thread touches. It stores into its
mapping, so what it stored survives its process, and the recorder, a process of
its own, survives the browser. A thread never waits for a message, only for room
in its ring, and only as the contract allows.

## Build and run

```sh
make recorder recording-verify
```

A live session starts and ends the recorder itself:
`REB_COMPLETE_RECORDING=1 make live`. By hand:

```sh
build/reb-recorder --directory SESSION/recording --session-id 42 \
  --socket SESSION/recorder.sock --token-file SESSION/auth.token
```

| Flag | Meaning |
| --- | --- |
| `--directory` | the recording folder, created user-only (0700, files 0600) |
| `--session-id` | the session's identifier, checked in every ring and every connection |
| `--socket`, `--token-file` | the control socket and the token already made for the session, as the artifact receiver uses them |
| `--main-ring-words`, `--worker-ring-words` | ring sizes, powers of two of at least 512 words; 4,194,304 (32 MiB) and 524,288 (4 MiB) by default |
| `--disk-reserve-bytes` | stop before less than this stays free; the artifact receiver's reserve, 4 GiB, by default (`REB_ARTIFACT_DISK_RESERVE_MIB` sets both) |
| `--max-rings` | rings held at once, 1024 by default |
| `--end-grace-ms` | how long to wait for live producers to end when asked to stop, 3000 by default |
| `--recover-only` | map the rings a dead recorder left, seal what they hold, write the manifest, end |
| `--no-full-sync` | for measuring a commit's cost only |

`SIGTERM` or `SIGINT` ends the recording, except that a recorder started with
`SIGINT` ignored keeps it ignored and only `SIGTERM` ends it: the launcher
starts it so, because Ctrl-C in the terminal that runs a live session goes to
the whole foreground process group, and the recorder must outlive the browser
it records. The exit status says how: 0 closed, 1
error, 2 usage, 3 closed after stopping for a full disk, 4 not closed.

## What the recorder does

- **Hands out rings.** The browser, over the authenticated socket, asks for
  `main_rings` large and `worker_rings` small ring files for a page process. The
  recorder creates them, preallocates every byte so that a page storing into one
  can never fault for want of disk, and sends the descriptors with `SCM_RIGHTS`
  (up to 16 per request, [protocol header](../../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_recording_protocol.h)).
  A thread claims a ring with one compare-and-swap in the ring itself, so no
  message is sent when a worker starts. Rings no thread claimed are removed when
  their process is released or the recording ends.
- **Drains rings.** One thread stores every finished word into the stream's
  chunk files, then frees the ring. The producer's `finished` count orders it:
  a word is read only after it is counted. The ring header, the producer side
  and this side are one header,
  [`native_recording_ring.h`](../../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_recording_ring.h),
  which the browser overlay compiles too.
- **Commits.** Chunk files are fsynced as a group every 250 ms
  (`F_FULLFSYNC` on macOS, which reaches the drive), and the manifest is
  replaced whole every 2 s and whenever a stream is sealed. The manifest grows
  with the chunks, 98 bytes each: at 100 GB (6,400 chunks, in one stream or
  spread over 1,024) it is 0.6 to 0.75 MB, and a rewrite took 2 ms to serialise,
  under 1 ms to write and 5 ms to sync on an Apple laptop at load 36, so the
  cost stays below 1% of a core. A ring file is removed only after the chunk
  files and the manifest that lists its sealed stream are durable.
- **Seals streams.** A stream the producer ended is `ended`. A producer whose
  process is gone leaves its finished words and the word it had in progress,
  which the recorder stores as the stream's last word without reading records
  (`producer_gone`); only the verifier judges that word. A producer that stopped
  waiting is `gave_up`.
- **Beats.** The heartbeat runs on a thread of its own, every 100 ms, whatever
  the drain is doing. Producers read it: a heartbeat older than 10 seconds, or
  30 seconds without progress, makes a producer give up and carry on unrecorded.
- **Survives itself.** A recorder that is killed leaves its rings, chunk files
  and manifest. A recorder started again over the same folder maps the rings,
  resumes each stream's last chunk where its words end, frees the words the
  dead recorder stored but did not free, and goes on within the producers' 10
  seconds without a loss. It reads back only the open chunk and the chunks
  sealed after the manifest it finds: a sealed chunk that manifest lists keeps
  the digest it was given when it was written, and is not read, because a
  recording can hold tens of GB and a producer gives up when nothing is drained
  for 30 seconds. A chunk damaged while no recorder ran still fails the
  verifier, which is also why the restart must not hash it again. The launcher
  starts it again after a crash, up to three times. After a crash that nobody
  answered, `--recover-only` seals the streams from the rings and chunk files.
- **One recorder per folder.** It holds an exclusive `flock` on `recorder.lock`
  in the folder for as long as it lives. A second recorder over the same folder
  refuses to start, and the backend's `capture clear` refuses to remove a
  recording while the lock is held. The kernel frees the lock however the
  recorder ends, so a crashed recorder never leaves a stale one.
- **Stops cleanly on a full disk.** Before it would leave less than the reserve
  free, or when the volume refuses a write, it stops storing, says
  `recorder state: stopped` in every ring so that waiting producers give up at
  once, seals every stream as `disk_full`, writes the manifest into a reserve of
  2 MiB it kept back for this, and exits with status 3. Whichever write meets
  the full volume first, the manifest's or a word's, stops all storing before
  the reserve is handed back, so that no word can take the space the manifest
  was given. The recording says why
  in `incomplete`.
- **Does not trust a page's header.** A page maps the ring read and write, so
  it can write anything. The recorder keeps the process, thread and kind it saw
  at the claim, treats a process ID that falls back to 0 or to the retired value
  as a lost stream, believes `finished` only within the ring (not more than one
  word below the words it has already stored, not more than the capacity above
  them), checks the ring file's size on every beat,
  and runs every touch of a ring under a fault guard
  ([`fault_guard.hpp`](../../src/recording/fault_guard.hpp)): macOS has no file
  seals and an immutable flag would stop the recorder from removing its own
  rings, so a page that truncates its file raises SIGBUS in the recorder, which
  seals that one stream as `lost` and goes on. A sanitizer build owns those
  signals; the guard is absent there and its tests say so.
- **Frees a ring once.** A ring nobody claimed is retired with a compare-and-swap
  of its process ID from 0 to `0xFFFFFFFF`, then removed, so a page that still
  holds the descriptor cannot claim a ring nobody reads. The count of threads
  that found no ring is summed over every ring of a process, sealed ones
  included, when the manifest closes, so the header page of a removed ring stays
  mapped; the rest of its file is cut away first when no thread writes it any
  more, so that a full volume gets its blocks back for the last manifest.
- **Counts what it was asked for.** Rings for one request are summed in 64 bits
  and refused past the limit. The descriptor limit is raised to what
  `--max-rings` needs (two descriptors a ring and a margin), capped by the hard
  limit; when that is lower, `--max-rings` is lowered to fit and the reason the
  manifest gives for a refused ring says so. The disk reserve is measured with `statvfs` before every batch, not
  once, because another writer shares the volume.
- **Keeps draining when the browser dies.** The control connection is only for
  grants. When it closes, the recorder drops the rings no thread claimed and
  keeps every claimed one until its producer ends or its process is gone.

Anything it cannot keep whole is named in the manifest's `incomplete` list: a
ring that could not be created, a thread that found no free ring (counted in the
ring header), a stream still running when the recorder stopped, a damaged chunk
file.

## Check a recording

```sh
build/reb-recording-verify SESSION/recording            # text, exit 0 only if complete
build/reb-recording-verify --json SESSION/recording     # the same as JSON
build/reb-recording-verify --json-out report.json SESSION/recording
```

It reads the files alone and checks conditions 1 to 4 of "Complete" in the
contract for every stream, and says which one fails and where. It treats the
recording as incomplete when the manifest is not closed, lists a reason,
or leaves a stream folder out. Condition 5, that a decoder consumes every word,
is not its job and is always reported as not checked. The launcher runs it when
the session ends, writes `recording-verification.txt` and `.json` beside the
recording and puts its verdict into the line that says why the session ended.
A recording that holds no stream reads `EMPTY` there, never `COMPLETE`. The
commands for a first live check with a Brave build, and what the verdict must
say, are in
[the live check](../../docs/development/complete-recording-live-check.md).

## Tests

`make check` and `make sanitize` run four programs:

- `tests/recording_ring_test.cpp`: ring layout offsets, claims, wrap, waiting
  and giving up (silent heartbeat, 10 second bound, recorder stopped, no
  progress), a recorder restarted while a producer waits.
- `tests/recording_transport_test.cpp`: ended streams; producers killed at
  random moments and after every store of the writer's mechanics (an exact
  prefix every time, including kills inside a record's words where the prepared
  `1` stands); 64 streams at once; the recorder as a process with the real
  socket, token and descriptors; a stalled, a killed, a restarted recorder; a
  full disk by the reserve and a real full volume (APFS image, macOS only).
- `tests/recording_verify_test.cpp`: every kind of file damage is found by the
  condition it breaks and none is reported whole; the rules for the word in
  progress, coverage and record shapes; what is not complete (no stream, an
  ended stream without its `stream_end`, a short chunk before the last, a
  stream listed twice) and which stray names are ignored.
- `tests/recording_hardening_test.cpp`: a hostile or unlucky page and a hostile
  host. No page claims a ring; a ring claimed after the recorder gave it up;
  `unserved_threads` of rings already sealed; counters that run backward or
  past the ring; a ring file cut short; the descriptor limit raised and
  clamped; Ctrl-C with SIGINT ignored; the order of the manifest, the syncs and
  the ring unlink, and the blocks a removed ring gives back; a grant sum that
  overflows; a recorder adopting a ring and a torn word; a chunk that changed
  while no recorder ran keeps the digest it was sealed with, so the verifier
  finds it; a producer still running at the end; a disk reserve measured
  against another writer.

The launcher's own start and restart of the recorder are checked by
`tools/check-recorder-launch.mjs`, which cuts `start_recorder` and
`restart_dead_recorder` out of the launcher and runs them against stand-in
recorders: ready, exits at once, never ready, killed, ended on its own.

The writer's own mechanics are checked in V8 by
[`tools/check-native-recorder.sh`](../../tools/native-recorder/README.md).
