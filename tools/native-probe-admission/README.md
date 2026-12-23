# Renderer admission component regression

Run `make native-probe-admission-check`. The test compiles the actual checked-in
renderer sink, renderer transport, and shared-memory queue. Minimal test-only
Chromium/Mojo boundaries provide deterministic time, borrowed mappings, a frame
lookup pause, and notification counters. No browser is launched. Production
sources are neither extracted nor rewritten by the harness.

Checks cover full-ring recovery and sequence/drop accounting, concurrent
same-site callers, saturation, disable and same-/different-session
reconfiguration with a producer paused after its claim, preservation of newer
accepted/failed claims, masked/malformed/expired events, expiry immediately before
transport admission, property/network callbacks, Canvas creator-event admission, notification
coalescing, the frame attribution a network request record shares with its
sibling collectors, and allocation-free disabled calls. A fresh thread first
drives every inactive renderer hook and checks that none allocates, including
the per-thread state the sink makes only for active capture, and that V8's
runtime buffer gate is closed until a configuration with the VM category
opens it. Looping/waiting in the fixture controls deterministic races; production
probe calls make one claim CAS and one TryPush call. The existing queue is
lock-free, not wait-free; its internal contention retries are unchanged.

Script cookie cases (`script_cookie_tests.h`) drive the renderer cookie sink
with a fixture script frame in place of the V8 provider: metadata-only calls
are allocation-free and record nothing; writes carry name, value digest,
lengths, frame and position; reads aggregate at powers of two with the
configuration-end remainder; and a full table and the Network category stay
visible. A `document.cookie` read records one name record per cookie name it
returned, split as the page would, with a name held twice counted once, at
most 360 names, and every name past that bound or past a full table counted on
the read record, which is then recorded at once; the sink allocates nothing on
a read once a configuration has its table (Blink's UTF-8 conversion of a
non-ASCII jar is outside the sink).

Native JavaScript dispatch cases check the byte-exact 128-byte payload and every
validation rule, the 44-byte site records, the inactive epoch, expiry and VM
category refusal, the 64-per-site and 256-per-configuration budgets with their
coalesced gaps, ring-full claim release, transport and input gaps,
compiled-before-arming gaps per slot, and the fixed site list. The V8-facing
calls are checked not to invoke the frame-id provider.

Native JavaScript invocation cases check the disabled, allocation-free path,
category and expiry refusal, an armed configuration with no call, the
64-per-site start budget with its coalesced gap, the exact site match, the
digest opt-in, inside, none, unknown and worker request reads with the
256-record request budget, after which a loader start reads neither the
invocation context nor the frame, status gaps per slot and the fixed site
list. The open-start cases check that a settle closes only its own admitted
start, including when the ring drops its record, its input is refused or its
document went away, and that the settle of a start the site budget refused is
not recorded and closes nothing. The budget-cap cases check that starts
refused as input, and Blink's refusals of starts from a detached document,
spend budget; that a spent site, configuration or request budget stops
admission while the ring is full; and that the held gap is written once,
before the next start or settle record or when the configuration ends.

Native guest cases also check that full document and activation tables are
reclaimed (least recently sampled document; activation that is not an ancestor
of the one being sampled) and refuse only a table of ancestors; that a capture
the transport refuses frees its sample index and fills each sequence slot it
took with a gap, as refused Wasm dispatch and call_indirect records do; and
that a module verdict overwritten in the 256-entry ring is detected and resent.

Skipped Wasm steps (`wasm_skip_tests.h`) run the sink against the real skip
cells, windows and scope of V8 patches `0037` and `0041`, taken out of the
patches, with a few lines that play the instructions Liftoff emits. The same 400,000 pseudo-random steps
over 96 sites run once with every step calling and once with skips, for four
budget policies and three seeds, through window turnovers, a reset, a queue that
is full over a window's start, artifact credit that is short over a window's
start and comes back inside it, and the session's end. The records, gaps,
identities and omitted counts must be equal in order, bytes, sequence and time.
A second case ends the skips from another thread while the loop runs; none may
stay open past the last deadline, and each step is a call or a skip. The others
check that a timed session's last omitted count is published before its limit,
that the open window of a capture stopped by hand is counted before the queue
closes, through the production transport and queue and while the loop runs,
that no step is skipped before the gap that names it is stored, that skips no
window can claim join no window's count, and that steps between sessions, and
those of a worker or worklet once its scope gap is stored, call nothing.

Stream end cases (`stream_end_tests.h`) hold a dispatch count over its budget
and invocation gaps a full ring refused, and let the page make no later record.
The test answers the renderer's ask as the browser does and runs the transport's
IO tasks on a thread of its own, which may ask for no frame. Both must be in the
queue before it closes: at a stop by hand and before the time limit, in a paced
session, in one that keeps every Wasm record and in one with the VM category
alone. A closed queue first refuses both, as before the change. A ring that is
full at that moment delays the page's word until the gap is stored, and a page
that never leaves its loop has every step in a sample or in the count and each
of 1,000 held gaps written once, while it writes some of them itself.

Held record cases (`held_record_tests.h`) use the same session for what else
waits in a renderer. Cookie reads that were no power of two are written at a stop
by hand and before the time limit, name the thread that read, and are never
counted twice while the page reads on. A page thread that stops inside the read
table's lock is never waited for: its reads are written once it lets go, or named
by one gap. A reason that is given once and met a full ring is written with the
thread, frame and time of a thread that has ended, after the next record the ring
takes or before the queue closes, in its own session or in none; each kind of
such a reason is made once, 1,024 are held at a time, and the omitted count of
the last Wasm window is held the same way.

Wasm module backlog cases (`wasm_backlog_tests.h`, issue #561) hold the whole
256 MiB artifact credit while 100,000 `br_table`, `call_indirect` and trap
executions run on one thread. Each stream writes one named `_module_backlog`
gap per window; `br_table` and `call_indirect` add their 32 overflow
identities and, when the window closes, the omitted count. No refused record
reaches the browser, takes a sequence number or a sample index, or allocates,
a record whose module the window already carried is still kept, and the
credit is exact to the byte when it frees: one byte short of a module the
record is still refused, with exactly its size free it is sent. A refused site
past 16 MiB in its module keeps its real offset. A record charged and then
refused by the transport returns its credit to the byte, while a sent one keeps
it for the browser. A guest capture the credit refuses spends no sample or
sequence number and is named once per configuration; a capture whose snapshot
fails, whose send is refused, whose configuration retires during the copy or
that loses the last sample to another thread returns its credit too, and a
spent sample limit is named before a module backlog.

For ASan/UBSan, run:

```sh
REB_PROBE_TEST_SANITIZERS=address,undefined make native-probe-admission-check
```

This is component evidence only. It does not validate Chromium declarations,
real Mojo wakeups, OS shared-memory lifetime, native browser execution, or
end-to-end delivery. Renderer admission can still be followed by downstream
loss. Mapping reclamation and browser drain fairness are separate concerns.

Recording cases (`recording_sink_tests.h`, `recording_relay_tests.h`) check the
renderer and browser halves of the complete recording
([contract](../../protocol/native-recording-stream-v1.md)). The real
`renderer/native_recording_sink.cc`, `browser/native_recording_relay.cc`,
`browser/native_local_ipc_client.cc` and the transport hooks are compiled
against these stubs together with V8's own stream writer, which the script
extracts from V8 patch `0028` (`recording_v8_shim.cc` gives it the isolate and
the `v8::` functions around it), the recorder and verifier sources, and the
recorder program (`REB_RECORDER_BINARY`, built by `make recorder`). They cover:
rings refused outside a complete recording and when another session's, not a
ring, cut short or missing; the main thread taking the largest ring and workers
the smallest; V8's stream and the events a thread emits reaching its ring in
order, ended by `stream_end`; a thread with no ring counted once and the
browser asked once for more; a thread that waits for room giving up within a
wait slice when the configuration ends; event copies surviving a full queue;
V8 refusing a stream; a renderer whose V8 does not record making none of the
sink's state; a worker that starts before the first ring arrives, counted in the
first ring a thread claims; a second isolate on a thread, counted; the relay with
no switch, with no recorder and with a recorder that never answers; an announce
that fails, counted and written to the status file by a task that may block, and
one the recorder refuses; a reply whose descriptors differ from its rings
(`FakeRecorder`, a socket that answers wrongly); a release that waits for
nothing; and the whole chain, from the announce and the relay's request to a
recording the verifier finds whole, with the process listed. Only what Chromium itself does (sandbox,
Mojo handle passing, threads and teardown order) is left to a Brave build.
