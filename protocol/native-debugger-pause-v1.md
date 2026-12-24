# Native debugger pause v1

Status: this contract, the backend half, the interface and the browser half
(Brave `0024`, Chromium `0050`) are implemented. The browser half was merged
by maintainer decision before it had been compiled; the v0.6.0 Brave build
(source `5d0a7972`) contains it, and the whole path was verified live on that
build on 2026-12-13, as listed under [Live verification](#live-verification).
The browser half needs V8 `0055`, which reads an object in pages and without
running the page, bounds the text of a value, checks a condition before it is
set and asks whose code may stop.
It runs only in a session that turns the experiment on (Gate below); in any
other session `get_native_debugger` reports the pausing debugger
`unsupported` and every pausing action is refused before anything is sent.
Browser requirements below is what an implementation has to do; it is the
authority for both sides, and the contract peer in
`apps/origin-trace-backend/src/native_debugger_pause/` (`engine.rs` and
`peer.rs`) is read against it exactly as a browser is.

Phase 3 of [#434](../docs/product/native-debugger-v1.md). Phase 1,
[native debugger observation v1](native-debugger-observation-v1.md), keeps
working unchanged: it records without pausing, it is the only one of the two
that covers workers, and it is where the XHR, event listener, DOM mutation
and CSP violation cases live. [SAFETY.md](../SAFETY.md) governs this
experiment.

## What this is not

No remote debugging port is opened and no Chrome DevTools Protocol endpoint
exists. The renderer builds and reads inspector protocol messages in process,
because that is V8's only interface to breakpoints, call frames and scopes;
those messages never cross the socket, and nothing outside the renderer can
send one. The socket below carries fixed binary frames with this contract's
own JSON bodies.

The DevTools XHR, event listener, DOM and CSP breakpoints are not here.
`V8InspectorSession::canDispatchMethod` serves Runtime, Debugger, Profiler,
HeapProfiler, Console and Schema; those four breakpoints are Blink's
DOMDebugger domain, which a session does not dispatch, and the DOM one names
a DevTools DOM agent node id this contract cannot produce. Pausing on them
needs Blink hook points of its own, which a later phase can add once it can
be compiled. Phase 1 records all four without pausing today.

A manually opened DevTools window shares V8's pause state with this
experiment: both attach sessions to the same context group, so a stop in the
selected document is one stop for both, a lease here can resume it while
DevTools holds it, and the exception mode is whichever was set last. Apart from
such a stop, what each of them waits for, a pause or a step, is its own: neither
uses up, hides or takes back that of the other, whether the window is on this tab
or on another one of the process. Do not open DevTools on the document you are
debugging.

A pause is not confined to one document, and this contract does not claim it
is. An inspector session belongs to its local root's context group, and a
pause stops that renderer's main thread, so every same-process document on
it, the parent page and its sibling frames included, stops with the selected
one until the page runs again.

What is confined is narrower than "one document", and these are the exact
limits:

- Only code of the selected document stops the thread for this debugger. V8
  asks before each stop whose code it is, and the other documents of the group
  run on through a waiting pause, a step, a breakpoint, an exception and their
  own `debugger;`. Whose code it is counts, not whose builtin that code calls.
- A breakpoint names one script by its id, or a URL. V8 sets one by URL in
  every document of the group. In another document it stops nothing and counts
  no hit, but its condition, or a logpoint's message, is still evaluated there.
  With a DevTools window on the tab, that window stops there: V8 tells it of a
  breakpoint whoever set it.
- Two stops are told wherever they are: one the page was already in when the
  document was selected, and memory running out. The reason that comes with a
  stop does not say so: with a `pause` waiting, V8 gives memory running out as
  one of two reasons. The browser therefore looks for itself which document each
  stop is in. A stop in another document is not read: no frames and no values
  are produced for it, its two records name the document it was in, and a
  conforming browser ends it as described under Browser requirements. It still
  stopped the thread until that resume takes effect.
- A paused stack is whatever V8 reports for the stopped thread, which is not
  the same as "only the selected document". When a same-process document of
  the group calls into the selected one, its frames are on that stack, and
  their scopes can be read with `get_properties`, because the pause happened
  inside the selected document's code with its callers above it. A researcher
  selecting an iframe can therefore read values from a same-process parent
  that called it. That is the shape of a JavaScript call stack, not a leak
  this contract can close; it is why selection needs confirmation and why
  values are gated on Full access.

## Gate

| Layer | Gate |
| --- | --- |
| Session | Off unless one session names it: the start panel's Pausing debugger (experiment), for that session and Retry of its start when the start failed before the session ran, never saved, never read from the app's environment and dropped by Start Again after a session that ran; `REB_NATIVE_DEBUGGER=1` for `make live`; `native_debugger` for `start_live_session` and `reb-api session start`, never inherited from their environment. Never in a passive observation session. The session context reports it as `capture_options.native_debugger`. |
| Browser | `--reb-native-debugger=<socket path>`, which the launcher passes only for such a session, with the socket in a fresh 0700 directory. Absent, nothing is created: no agent, no inspector session, no socket. The renderer receives the switch without its value. |
| Backend | `--native-debugger-socket`, passed by the same launcher. Unset, every action is `503` and the state is `availability: unsupported`, `reason: browser_debugger_unsupported`. |
| Document | `select_document` with `confirm_pause`, naming one Console document id. |
| Lease | Every pause holds one, at most 60,000 ms, kept and enforced by the browser. |
| Authorization | Ends after 300,000 ms with no command at all, so a client that goes away leaves nothing armed. |

Cost when off is one command-line check per frame, in
`NativeDebuggerPauseAgent::CreateIfEnabled`. There is nothing else to pay:
this experiment adds no probe to a hot path, because V8's own breakpoint
machinery does the pausing. Without the switch no observer, inspector
session, channel, breakpoint table, lease or socket is created, and nothing
allocates. With the switch and no selected document, the per-frame observer
exists and holds nothing else.

## Authorization

`select_document` names `target_id`, a Console document id: the same identity
`get_native_console` and `get_native_debugger` threads list, and itself one
document generation. A navigation retires that id and the Console hands out a
new one, so there is no second identity for the two sides to keep in step and
no epoch to guess. Every later action repeats the same `target_id`.

A `target_id` the browser no longer has is `stale_document`, whatever this
connection selected, and that guard runs first: only a document that still
exists can be reported `not_authorized`. Looking a target up has no side
effect of its own, so running this guard first costs nothing and tells a
client the more specific thing. Nothing is remapped and nothing is retried.

When the authorized document goes, its authorization goes with it, in the
browser and not only in the backend, and [the page runs again
first](#when-a-document-goes). The next state read reports `document: null`
and why in `last_clear`, answered by the browser from what the renderer told
it rather than by asking a session that no longer exists.

`navigated` covers every way the authorized document itself goes away: a
navigation, being stored into the back-forward cache, the frame being removed
and the tab being closed. `peer_lost` is for one thing only, the renderer
process ending while its document was still the one shown, which a crash does.
A crashed page takes its child frames out of the tab, and a selected one reads
`peer_lost` like the page does: the crash ended it, not a page that moved on.
`idle` is the authorization ending on its own. A client told `peer_lost` for a
document that navigated would look for a broken connection when the page simply
moved on.

Being stored into the back-forward cache does not retire the Console document
id: a restored document keeps the id it had, so `select_document` with it can
succeed again. What ends is the authorization, which is why that case is a
`navigated` clear and not a stale id. A client that goes back and wants the
debugger again selects the document again.

One document is authorized at a time, and only `select_document` changes
which. Any other action naming a document that is not the selected one is
refused `not_authorized` before anything is attached or detached, so a stale
or wrong `target_id` cannot take the selection away from the document that
holds it.

Selecting a second document resumes and disarms the first: the browser drops
the agent pipe, which fires the renderer's own disconnect handler, and a
second selection of the same frame is discarded in the renderer before the
new session binds. The reply is the new selection's own state, which a fresh
session answers: nothing paused, no lease, `resumed` false. `last_clear`
describes the authorization being read, so it is null for the document that
replaced another. `replaced_document` names the one it replaced for as long as
the new selection lasts, so a second user of the session learns who took the
debugger away; the event records say so too. A `release_document` reads
`released`, a navigation `navigated`, an authorization no command touched for
the idle bound `idle`, and a lost renderer `peer_lost`.

## When a document goes

**A stopped page is let go before its document goes, on every way out.** The
renderer resumes the page and drops its breakpoints while the document still
stands. Until 2026-12-23 it did not: a swap or a detach under a pause ended the
inspector session in the middle of Blink's own teardown, and the renderer
crashed. A reload, a link to another site and a closed tab all did it.

Which process notices first depends on the way out. The browser holds a
navigation back before it replaces a stopped document, and is told when a tab
closes, when the frame host stops being the shown one, and when it is deleted.
It then drops the pipes, which the renderer's IO thread hears while its main
thread stands still. The renderer is told by Blink before a document unloads and
before a frame is detached. Either is enough on its own, and both can come.

### What a stopped page still does

Blink runs no listener of a stopped page. So the stop ends before the document
unloads, and the order is the one of a page that never stopped: first the rest
of the task it was stopped in, then `pagehide`, `visibilitychange` and `unload`,
and then it is gone. What one of them sends with `sendBeacon` is sent. Nothing
is skipped, and nothing runs twice. The browsers before #799 ran none of the
three when a tab closed or the next page was of the same site.

- **A navigation** waits, once it is ready to replace the document, until the
  page runs again. It waits 500 ms at most: a page in a native call or behind a
  dialog hears of it later than that and is replaced all the same. This covers a
  link, a reload, Back, `about:blank`, another site and another process, for the
  selected document and for every frame around it. A download or an answer
  without a page replaces nothing, so the page stays stopped.
- **A tab that closes** lets the page go when it asks the page for its goodbyes.
  Chromium gives a page 500 ms for them, whether it was stopped or not.
- **Where the browser cannot come first**, the renderer ends the stop at the
  first of these steps: when the page stops just as the navigation goes through,
  and when an evaluation of a client, or script in another process, removes the
  frame. The three events then come before the rest of the stopped task.

All of these read `navigated`. A navigation that is cancelled in the moment it
waits has ended the authorization too, and its document can be selected again.

A page that runs keeps its breakpoints. One in a `pagehide` handler stops there
when the next document takes the place of this one in the same frame. When the
browser swaps the frame, it has disarmed this one by then.

Two things are not said. Another document of the same process that goes while the
selected one is stopped says no goodbye: the stop is not its own, and stays, as it
does with Chrome's own debugger. A page whose process crashes says none either.

A closed tab is only ever told of as deleted. That matters when another tab
shares its process: the process lives on, so the pipes do not end by themselves,
and the message that would take the frame waits on the stopped thread, on which
the other tab stands still as well. The browser before #799 did not listen to
it. The stop of the closed tab stayed, with no document left to resume, until
its lease ran out.

| Way out | Who acts | `document` | `last_clear` |
| --- | --- | --- | --- |
| a commit in the same frame, a reload included | browser for a stopped page, renderer for a running one | null | `navigated` |
| a swap to another frame or process, a reload included, whichever process is first | browser for a stopped page, either for a running one | null | `navigated` |
| a swap whose message waits for the stopped page | browser | null | `navigated` |
| a closed tab or window, however it was closed | browser, or the renderer of a running page | null | `navigated` |
| the last tab of a process, which ends with it, a selected child frame included | browser | null | `navigated` |
| a removed frame | renderer, or the browser when a parent in another process removes it | null | `navigated` |
| the parent of a selected child frame reloads | browser | null | `navigated` |
| the back-forward cache | browser | null | `navigated` |
| the renderer process crashes or is killed, a selected child frame of its page included | browser | null | `peer_lost` |
| another document is selected | browser | the new one, `replaced_document` the old | null |
| the same document is selected again | nobody | unchanged | unchanged |
| `release_document` | renderer | null | `released` |

What it means for the state the page is in when that happens:

| State | The page | What is owed |
| --- | --- | --- |
| running | runs on | nothing |
| paused | runs before the document goes | nothing |
| paused with a command waiting | runs before the document goes | the command does not run and answers `stale_document`; one that was already sent and lost its pipe says that it may have run |
| stepping | runs; the step lands nowhere | nothing |
| stopped in another document | runs | nothing |
| inside `evaluate_on_frame`, when the expression itself takes the document away | runs once the expression returns | the value, without an `object_id`, `resumed` true, and a `reason` that says the document went |

Selecting the same document again is the one row that keeps a pause: the page
stays stopped and its lease stands. `tools/check-native-debugger-pause.sh` runs
every way out in every state against the real host, agent and session, and checks
what the page still did, in which order.

## Lease

A lease exists while a pause does. The renderer creates it when the page
stops, before the main thread enters the nested loop, and tells the browser
then: V8 delivers `Debugger.paused` to the channel and only afterwards calls
`runMessageLoopOnPause`, so that message is written while the thread can
still write. The browser starts the deadline from that notification, so a
pause nobody ever asks about still has one.

| End | `lease.state` | Page |
| --- | --- | --- |
| `resume`, or a step | `released` | running |
| `release_lease` | `released` | resumed now, reported |
| 60,000 ms elapsed | `expired` | resumed by the browser, reported |
| navigation, `release_document`, a replacement, the idle bound, or a lost browser-side connection | `released` | running |

The browser holds the deadline and resumes without being asked, so a client
that stops calling, crashes or closes its socket cannot leave a page frozen.
It can still leave the page interrupted for a while: its breakpoints stay
armed until the authorization ends, which is up to 300,000 ms after its last
command, and every hit in that window stops the page again for up to the
60,000 ms lease. "Nothing left armed" is true at the end of the idle bound,
not at the moment the client disappears. A researcher who wants it gone now
sends `release_document`.
`lease.expires_in_ms` is 0 for any state but `active`. A command naming a
lease that is no longer active is `stale_lease`; it is never retried and
never silently applied to a newer pause. A step takes a fresh lease for the
pause it lands on, so stepping does not extend a lease past its deadline.

## Socket

One Unix stream socket, `0600`, in a `0700` directory, owned by the user,
same checks as [live Wasm](live-wasm-instance-v1.md): the backend refuses a
socket that is a symlink, is group or world accessible, or has another owner,
and the browser replaces only a socket this user already owns. One request
and one reply per connection. Read and write deadlines are two seconds, and
a command the browser could not answer inside them does not run afterwards.
A `state` read never waits that long for a page: a renderer that has not
answered within 500 ms, because it is in a long native call or shows a dialog, is
answered for by the browser, with the state it was last told and `renderer:
not_answering`. A long script is no such thing: commands interrupt it, so a page
in a loop answers at once, takes a breakpoint and stops in the loop for `pause`.

Commands run one after the other, in the order their connections were accepted. A
`state` read does not take a turn: it is answered beside a command that the page
has not answered. The browser before #799 took both in turn, so such a read took up
to 2,500 ms. 32 requests can wait at once; a connection past that is closed with
nothing of it read.

The deadline is derived from the moment the connection was accepted, less a
margin for writing the reply, and it is carried to whatever runs the command.
Deriving it from a command's turn would make one that waited look fresh, with a
full two seconds from there, while the client gave up long before. A conforming
browser stamps the deadline at accept time and refuses, rather than runs, a
command that reaches the session after it.

Request header, 48 bytes, little endian:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | magic `0x44424552` |
| 4 | 2 | version 1 |
| 6 | 2 | operation |
| 8 | 8 | request id, nonzero |
| 16 | 8 | target id, 0 for `state` |
| 24 | 8 | zero |
| 32 | 8 | lease id, 0 when the action names none |
| 40 | 4 | payload length, at most 16,384 |
| 44 | 4 | zero |

Response header, 32 bytes, little endian:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | magic `0x44424552` |
| 4 | 2 | version 1 |
| 6 | 2 | status |
| 8 | 8 | request id, echoed |
| 16 | 1 | paused: 1 while the page is paused after this command |
| 17 | 1 | zero |
| 18 | 2 | flags: bit 0 the page was resumed by this command |
| 20 | 4 | payload length, at most 1,048,576 |
| 24 | 8 | zero |

| Code | Operation | Code | Operation |
| ---: | --- | ---: | --- |
| 1 | `state` | 8 | `resume` |
| 2 | `select_document` | 9 | `step_over` |
| 3 | `release_document` | 10 | `step_into` |
| 4 | `set_breakpoint` | 11 | `step_out` |
| 5 | `remove_breakpoint` | 12 | `release_lease` |
| 6 | `pause_on_exceptions` | 13 | `evaluate_on_frame` |
| 7 | `pause` | 14 | `get_properties` |

Operations 15 and 16, `expire_lease` and `release_idle`, exist only between
the browser process and the renderer. The socket refuses them, so a client
can neither claim a deadline fired nor keep one from firing.

| Code | Status | Meaning |
| ---: | --- | --- |
| 0 | `ok` | The command ran. |
| 1 | `malformed` | The framing or body was refused before anything ran. |
| 2 | `stale_document` | `target_id` names no current document generation. |
| 3 | `not_authorized` | No document is selected, or a different one is. |
| 4 | `not_paused` | The command needs a pause and there is none. |
| 5 | `stale_lease` | The lease ended; the command was not applied. |
| 6 | `unknown_breakpoint` | No breakpoint of this connection has that id. |
| 7 | `unknown_object` | No object of the current pause has that id. |
| 8 | `limit` | A breakpoint, frame or value bound was reached. |
| 9 | `invalid_input` | A position, condition or expression the engine refused. |
| 10 | `evaluation_error` | The expression threw or ran out of time; its text is returned. |
| 11 | `unsupported` | This browser does not serve the debugger. |
| 12 | `busy` | A command arrived while this session was dispatching another. Nothing ran. The pinned V8 postpones interrupts inside its `DebugScope`, so this cannot happen during a paused evaluation; the guard stays because failing closed is cheaper than reasoning about every future caller, and no client should expect to see it. |
| 13 | `expired` | The deadline carried into the renderer had already passed, so the command did not run. No client reads this: the socket thread stopped waiting first and reported the outcome unknown. |

Every refusal carries `reason`, one short sentence of this program's that says
why: which of two arguments is missing, that V8 found no statement at that
position, or the syntax error in the condition.

The reply body is JSON and always names the action it answers, including
every refusal, so the backend reports the status it was told rather than an
outcome it has to guess. `status`, `paused` and the resumed flag appear in
both the header and the body; the backend refuses a reply whose body
disagrees with its header, or whose action is not the action sent, and
reports the outcome unknown rather than guessing.

A reply to a step or a resume says the page resumed and carries no pause.
The inspector quits the nested loop from inside that command and sends
`Debugger.resumed` only after the loop unwinds, which is after the reply, so
the pause the page lands on next is a later fact read from the state. The
contract peer defers its fixture the same way, so a test sees the same order
a client does.

## State

`GET /api/native-debugger` keeps its phase 1 fields and adds the pausing
ones. With a socket configured the read sends one `state` command, which
never pauses, steps, resumes or renews a lease; that is why it is classified
like `get_live_wasm` rather than as a pure local read, and why it is listed
from `--permission ask` upward. Phase 1 records are events, so `get_events`
and `wait_for_events` still return them at `read-only`.

| Field | Meaning |
| --- | --- |
| `availability` | `available` when the browser answered. `unknown` when it took the read and gave no readable answer in time. `unsupported` when nothing serves the debugger. |
| `reason` | `browser_debugger_unsupported` (no socket configured), `peer_unavailable` (nothing listens on it), `peer_not_answering` (with `unknown`), else null. |
| `policy` | `approved`: the SAFETY.md paragraph is in force. |
| `detectable` | Always true. The page can tell. |
| `active_indication` | The words the interface shows wherever the debugger is on, carried by every state read and every action result so an HTTP or MCP client holds the same notice. Null when no document is authorized. |
| `quiet_mode` | True when the browser ignores the page's own `debugger;`, so those never pause. Null when it is not known. |
| `renderer` | `answering`, or `not_answering` when the page's thread is in a long native call or shows a dialog and the rest is what the browser was last told. Null with no document. |
| `document` | The authorized selection and whether it is the top frame or a same-process iframe, or null. |
| `replaced_document` | The document this selection took the debugger from, or null. |
| `last_clear` | Why the authorization being read ended: `navigated`, `released`, `replaced`, `peer_lost`, `idle`, or null. A fresh selection has none, so replacing a document leaves this null on the one that replaced it. |
| `exceptions` | `none`, `uncaught` or `all`. |
| `breakpoints` | At most 64, each with its id, kind, script, bound position and hit count. A hit is a stop, the only thing either side can observe, so a logpoint's stays zero. |
| `lease` | The current or last lease, with its state, or null. |
| `pause_pending` | True after `pause` until the selected document stops or the pause is taken back. |
| `stopped_elsewhere` | True while the thread is stopped in another document of the same process and that stop is being ended. |
| `paused` | True while the page is stopped. Null when `availability` is `unknown`: a state that was not read does not say that the page runs. |
| `pause` | The current pause: reason, lease, call frames, async frames and scopes, or null. |

The fields `renderer`, `replaced_document`, `pause_pending` and
`stopped_elsewhere` are absent from the answer of a Brave built before
2026-12-23.

A pause has a `reason`: `breakpoint`, `exception`, `step`, `pause`,
`debugger_statement`, or `other` for a stop V8 made for a cause of its own.
`note` is null, or says in a sentence what could not be read or what V8 called
an `other` stop. **A page is never held without the state saying so**: a stop
whose message cannot be read at all is still a pause with a lease, `other`, a
`note` and no frames, and `resume` works on it. `exception` is the thrown value
of an `exception` pause, in the form `evaluate_on_frame` answers, with
`uncaught`; its object can be opened with `get_properties`.

A paused frame carries `index`, `function_name` (at most 128 bytes),
`script_id`, `line`, `column`, an optional `this_object_id` and its scope
chain of at most 64 scopes; `scopes_total` is there when a frame has more. A
scope carries `type` (`global`, `local`, `with`, `closure`, `catch`, `block`,
`script`, `eval`, `module`, `wasm_expression_stack`, or `other` for a type this
contract has no word for), an optional `name` (at most 128 bytes), and
`object_id`. A cut name has `function_name_truncated` or `name_truncated`. A
frame names no URL: `script_id` resolves through the `script_identity` records
the session already holds, the way a request stack does, so the same page
string is not stored twice.

Frames are numbered from the innermost, 0 to 1,023. `frames_recorded` counts
what the pause holds and `frames_truncated` says that the stack was deeper than
1,024. An index works in `evaluate_on_frame` whether or not the state shows its
frame. Scope contents are not in the state: they are read with
`get_properties`, so a state poll never pulls page values. A deep pause with
long names or many scopes can outgrow the reply's 1 MiB bound; the state then
shows the innermost frames that fit and `frames_omitted` is true.

What scheduled the running code comes in `async_stack`, nearest first: rows of
`cause` (`Promise.then`, `await`, `setTimeout` or the like, V8's own word),
`function_name`, `script_id`, `line` and `column`. `async_frames` counts them.
V8 keeps up to 32 asynchronous steps from the moment a document is selected, so
work scheduled before that has none. Async rows have no scopes and no index:
that code has returned. `async_truncated` says that there was more.

## Actions

`POST /api/native-debugger/actions` takes one strict JSON object within the
operation's `x-max-body-bytes`; every field is bounded far tighter, and the
command the backend encodes for the browser is at most 16,384 bytes. OpenAPI
defines the exact required fields per action and rejects unknown fields.
Every action names `target_id`; every action that needs a pause also names
the `lease_id` it believes is active. No action is retried, by this backend
or by the browser.

| Action | Adds | Needs a pause |
| --- | --- | --- |
| `select_document` | `confirm_pause` | no |
| `release_document` | | no |
| `set_breakpoint` | `script_id` or `url`, `line`, `column`, optional `condition` or `log_message`, `confirm_pause` | no |
| `remove_breakpoint` | `breakpoint_id` | no |
| `pause_on_exceptions` | `mode`, `confirm_pause` | no |
| `pause` | `confirm_pause` | no |
| `resume`, `step_over`, `step_into`, `step_out`, `release_lease` | `lease_id` | yes |
| `resume` without `lease_id`, which takes back a waiting `pause` | | no |
| `evaluate_on_frame` | `lease_id`, `call_frame_index`, `expression` | yes |
| `get_properties` | `lease_id`, `object_id`, `offset`, optional `limit` | yes |

`confirm_pause` is on every action that can make a page stop, including a
logpoint, which does not stop it: one confirmation covers arming the debugger
on that document, and a client cannot arm anything without it. `log_message`
makes a logpoint, which never pauses; it is sent as one literal
`console.log` argument, so nothing in it is interpolated, its text goes to
the page's console as in DevTools, and this contract records nothing from it.

A breakpoint's id is a nonzero decimal string the browser assigns. At most 64
breakpoints exist for one document; the 65th is `limit`. A breakpoint is
`line`, `conditional` or `logpoint`, never two at once. `resolved` is true
once V8 has bound it, and the bound `line` and `column` replace the requested
ones when V8 moves them.

`url` names a script by its whole URL, at most 2,048 bytes, and can name one
that has not loaded: the breakpoint is then `resolved` false with `script_id` 0
until V8 meets the script. It ends with the authorization like any other, and a
navigation ends that, so it cannot wait for the first script of a page that has
not begun.

A condition is compiled before the breakpoint is set, so one that cannot run is
`invalid_input` with V8's syntax error in `reason` instead of a breakpoint that
silently never stops. A condition that compiles and throws when it is evaluated
does not stop the page; the breakpoint's `condition_error` then holds the first
error, at most 256 bytes. V8 reports one error for each breakpoint and never
takes it back, so the condition may have worked since.

`pause` stops the selected document at the first statement it runs, however much
the other documents of the same process run before it, and `pause_pending` stays
true until then. A step that leaves the selected document, into another one or
past the end of its script, waits in the same way and lands at the next statement
the selected document runs. V8 is at one step at a time. When a breakpoint or a
`debugger;` of another document comes up on the way, or a DevTools window begins
a step of its own, V8 forgets how far this step was to go, so it lands at that
next statement too, which can be inside a function that `step_over` was to pass.
The other way round, a stop here ends a step that a DevTools window of another
tab in the same process is at. That one then lands at the next function its page
calls.

One way into the selected document is not seen. A WebAssembly module of another
document that was given one of its functions, and has called it many times, calls
it without V8's debugger. A pause or a step then waits on until the document runs
in any other way, and `pause_pending` stays true for the pause.

A waiting pause or step stops no other document and writes no record, but it
costs every document of the process time, which a page can measure. V8 drops the
optimized code it has when the wait begins, makes no more until it ends, and looks
at each function that is called. On an Apple silicon Mac that is 25 to 40 ns for a
function of a script, whose call takes 5 ns otherwise, and 250 to 400 ns for a
WebAssembly function, whose call takes 3 ns otherwise. A WebAssembly program in
another document that makes many small calls therefore runs about a hundred times
slower meanwhile. It goes on until the selected document runs a script, the
request is taken back, or the authorization ends, which is at the latest five
minutes after the last command.

`resume` without a `lease_id` takes a waiting pause back. It answers `ok` with
`resumed` false and says so in `reason`, `pause_pending` is false from then on,
and the selection, its breakpoints and the exception mode stay. A step that has
not landed ends with it. It never ends a stop: when the page has stopped in the
meantime it is `stale_lease`, and the reply's lease names that stop. With no
pause waiting it is `not_paused`. A `resume` that does name a lease never takes
a pause back, because a lease names one stop.

A result object carries the action, the status, `reason`, `active_indication`,
`paused`, `resumed`, the lease, and `pause`, `breakpoint`, `value` and
`properties`, each null when the action does not produce it. No command
result ever carries a pause: a step cannot know the one it lands on, and the
current one is read from the state. `active_indication` is the same notice
the state read and the interface carry, null when nothing is authorized.

This is the whole of it, and both the browser and the contract peer are read
against this table:

| Action, when it returns `ok` | `resumed` | `paused` | Body it adds |
| --- | --- | --- | --- |
| `select_document`, a different document | false | false | none; the new session holds no lease |
| `select_document`, the one already selected | false | unchanged | none; its lease is unchanged |
| `release_document` | true when it ended a pause | false | none |
| `set_breakpoint` | false | unchanged | `breakpoint` |
| `remove_breakpoint` | false | unchanged | none |
| `pause_on_exceptions` | false | unchanged | none |
| `pause` | false | false; the stop is a later fact read from the state | none |
| `resume`, `step_over`, `step_into`, `step_out` | true | false | none |
| `resume` without `lease_id` | false | false | none; `reason` says that the waiting pause was taken back |
| `release_lease` | true | false | none |
| `evaluate_on_frame` | false, or true when the expression took its own document away | true, or false then | `value`, with `kind` `error` and `threw` true when the expression failed |
| `get_properties` | false | true | `properties` |

An expression that ran is always answered with a `value`: a result that cannot
be read has `kind` `error` and says that the expression ran.

Selecting the document that is already selected is not a replacement. The
authorization, its breakpoints, the pause and its lease all survive, and the
reply describes that session: `paused` and the lease as they stand. Only a
selection that names a different document ends the one it replaces.

A refusal carries the action it refused, the status, and null for all four
bodies. `active_indication`, `paused` and the lease still describe the
session, because a refusal changes nothing about it: a refusal is not a way
to learn that nothing is armed. A refusal the browser process makes before a
command reaches the renderer reports what that process knows, which is
whether a document is authorized and whether it is holding a lease.

## Values

Every value the page can see is bounded and ephemeral:

| Bound | Value |
| --- | --- |
| Value text | 2,048 bytes, `truncated` when cut |
| Property names | 128 bytes, `name_truncated` when cut |
| Properties per page | `limit`, 1 to 1,024, 64 when absent |
| Live object ids per pause | 262,144 |
| Expression | 8,192 bytes |
| Evaluation deadline | 200 ms, then `evaluation_error` with V8's own text |

An object has no property bound. `offset` and `limit` go to V8, which makes
those rows and no others, so a typed array over a WebAssembly memory opens as
fast as a small one, and `total` is the object's real count. A page stops early
when its rows would outgrow the reply; `next_offset` is where to go on, and null
at the end.

The rows of a page are cheap; finding them is not always. A typed array, a
string and an array without a hole are counted, so any page of them takes under
1 ms at any size. V8 copies all entries of a Map or Set for each page, and lists
all keys of an array with a hole and of a plain object. One page of each,
measured with this V8 on an Apple silicon Mac under load, 2026-12-23:

| Object | One page |
| --- | --- |
| Map of 10,000,000 entries | 0.1 s |
| `new Array(10_000_000).fill(1)`, which has no hole | under 1 ms |
| The same array after `delete a[7]` | 0.9 to 2.1 s |
| Object of 1,000,000 properties | 0.3 to 0.5 s |

The length of a text costs nothing: a string, a description, a symbol, a source
and the key and value of an entry are cut before they are copied or joined, so a
Map of two texts of 64,000,000 characters reads in under 1 ms. Two values are
still made whole first: the `stack` of an Error once the page has read it, 50 ms
at that length, and a BigInt, 40 ms at 1,000,000 bits.

A page that takes longer than the two seconds of the socket is answered `408`
`command_outcome_unknown`. The page keeps its stop and its lease, and nothing of
it changed. Until V8 is done, a state read says `renderer: not_answering` and
other commands end the same way, without running later. Asking again does not
help: the list is made anew for every page, so an object that is too large once
is too large every time, whatever `offset` and `limit` are. Read a part of it
with `evaluate_on_frame` instead, for example `a.slice(5000000, 5000064)`, and
open the result.

A row has `name`, `kind`, `text`, `truncated`, `object_id` and `slot`:
`own`, `private` for a private field, method or accessor of a class, or
`internal` for what an object holds without a property, such as `[[Entries]]`
of a Map or Set, `[[PromiseState]]`, or a date's value. Own rows come first.
`kind` is `accessor` for a getter or setter, and `unavailable` for a row without
a value: a variable V8 has none for at this stop, which is not the same as one
that is `undefined`, or a property whose read threw, such as an export of a
module that has not run yet. The text of the second one gives the reason, as
`(not available: ReferenceError: later is not defined)`, and neither has an
`object_id`. When V8 could not list the object at all, the command is refused as
`unknown_object` with V8's error in `value`, which `reason` says. A WebAssembly local or stack value
reads as its number, with its type in `wasm_type`.

Only `evaluate_on_frame` runs JavaScript of the page. A stop, its frames and
scopes, the exception it stopped at and `get_properties` run none: while V8 reads
values for this contract, JavaScript is not allowed to start, and a read that
would need it is refused instead of made. So:

- An own accessor is reported as `accessor` and not called, whoever wrote its
  getter. That includes those of the browser, such as `document` and `location`
  of a `window`, and the `stack` of an Error.
- The text of an Error is made of its stored `name` and `message`, looked up along
  its prototypes, and of the frames V8 captured when it was made. The page's
  `Error.prepareStackTrace` is not called. A part that a getter or a Proxy stands
  in front of is left out, and so is a stored `name` or `message` that is no
  string. The text says so: `[name not read]`, `[message not read]` or
  `[stack not read]`. The class V8 made the object of stands before a name that
  was not read, so that the text still says what it is: an Error whose `name` and
  `message` are both objects reads `Error [name not read]: [message not read]`,
  and its frames follow. What the page stored is in the rows of the Error. Once
  the page has read `stack` itself, the text it got is stored in the Error, and
  that one is shown.
- The browser's own objects answer their `name`, `message` and `length`, a
  `DOMException` and a `NodeList` for instance. That is code of the browser, and
  it runs nothing of the page.

A getter is read by asking for it, with `evaluate_on_frame`.

Page text is not always Unicode. A lone surrogate is shown as U+FFFD, and the
number of them is in `lone_surrogates` beside the text (`name_lone_surrogates`,
`function_name_lone_surrogates`), present only above 0. The store and the
Console count them the same way, so U+FFFD without a count is the page's own.

Values belong to one inspector object group, which is released the moment the
page resumes, and their ids become `unknown_object` then. Nothing read while
paused is written to the event store, the artifact store, the request index,
a log line or an export. The in-app agent's transcript file is the one place
a tool result is kept, and a result from either debugger operation is written
to it without its result body. That bounds what the tool server put there; it
cannot bound what a model does with what it was shown, and an assistant
message that quotes a value is kept in that transcript like any other
assistant text. At Full access, which is the only level where a value reaches
a model at all, the researcher is the one who decides that. `evaluate_on_frame` runs page JavaScript on a paused
frame, so it can change the page; it carries the `code-execution` and
`live-target-mutation` effects.

Through `reb-api mcp` these values, and the page-derived names they are keyed
by, are returned only with `--allow-content`: a property name or a paused
function name can carry a secret as well as its value.
`x-reb-mcp.paused_values` declares both keys, and below that level each is
omitted like any other captured content while identifiers, positions and
counts are still returned.

## Browser requirements

The tracked overlay and patches implement this peer, and the v0.6.0 Brave
build serves it in a session that turns the experiment on. This section is
what a conforming implementation has to do, so the contract can be read
without it.

The control path is `backend socket -> browser process -> renderer IO thread
-> unpausable renderer task -> paused main thread`. A paused main thread
cannot serve ordinary main-thread Mojo, so the renderer must bind the command
receiver on its IO thread while the page runs, as
`DevToolsSession::IOSession` does, and hand each command to the local root's
`InspectorTaskRunner`, whose task type `FrameScheduler` never pauses.
`AppendTask` interrupts V8 and `AppendTaskDontInterrupt` does not, and this
contract uses the second for `evaluate_on_frame`, which runs JavaScript, and for
`get_properties`, as upstream does for both. A same-process
iframe is an ordinary selection: the session and the task runner belong to
the local root either way, and the exact document is still pinned by its own
token.

The pause itself is upstream's: `MainThreadDebugger`'s single
`ClientMessageLoop`, which an implementation must make sure exists, because
without it `runMessageLoopOnPause` returns at once and the page keeps
running.

Requirements a conforming implementation meets:

- **Every pause is reported to the browser process**, foreign ones included,
  before the main thread blocks. V8 delivers `Debugger.paused` to the channel
  and only then calls `runMessageLoopOnPause`, so that message can still be
  written. A lease therefore exists for every stop, and the deadline that
  ends it does not depend on a client. The lease a foreign stop takes is one
  no client can use: the selected document is not paused, so every command
  that needs a pause is refused, and the state reports no pause and
  `stopped_elsewhere`. It exists so that the browser's deadline is still the
  thing that ends the stop if the resume below never runs. A message that
  cannot be parsed is a stop too, and is reported as one.
- **The page runs before its document goes**, on every way out in the table
  above. The session ends while the frame still stands, never from a
  destructor of the frame's own teardown.
- **Every command is answered.** A reply callback that is moved into a task the
  frame no longer accepts, or left in a pipe that closes, is answered as
  `stale_document`; Mojo ends a renderer that destroys one unanswered.
- **No read waits for a page.** The renderer sends its state to the browser
  whenever it changes, before the thread stops in particular, so the browser
  can answer for a page that cannot.
- **V8 is told whose code may stop** (`Channel::acceptsPauseIn`, which Blink's
  `WebNativeDebugger::Client::AcceptsPauseIn` answers), and a request of this
  session goes on waiting until such code runs. An implementation that lets V8
  stop anywhere in the group and then asks again loses to a busy document: one
  with a 10 ms timer took every request before the selected document's 40 ms
  timer ran, and each of these stops wrote two records.
- **Without such a session V8 is as it was.** V8 has room for one request, the
  pause or the step of whichever session asked last. A session that says at its
  start that it limits its pauses (`Channel::limitsPauses`) keeps its request
  beside that one, and all that this needs is asked for only while such a session
  is attached in the process. A DevTools window without one runs V8's own code.
- **The document of every stop is looked at**, whatever reason V8 gives for it.
- **A foreign stop is ended from inside the loop.** Calling `Debugger.resume`
  during the pause notification is not enough: V8 calls
  `runMessageLoopOnPause` afterwards regardless, and a quit requested before
  that loop starts is lost. The resume has to be posted as an inspector task,
  which runs inside the loop.
- **A deadline operation is never dropped.** `expire_lease` and
  `release_idle` are the browser's own, and an implementation that cannot run
  one at the moment it arrives runs it as soon as it can rather than refusing
  it: refusing would leave a page paused past the deadline that exists to
  prevent exactly that.
- **The inspector session, its channel and the object that reads it outlive
  any dispatch on the stack.** V8 defers destroying a session while a
  dispatch is on the stack, and page script can destroy the frame from inside
  an evaluation, so a reference has to be held for the whole command, and no
  callback may run after the authorization has been cleared once.
- **The identity guards run in the contract's order** and the browser refuses
  a non-selection command naming another document with no side effect at all.
- **Refusals carry what their maker knows**, as the reply-shape table says, and
  a `reason`.
- **Records name the selected document's frame**, taken once at selection,
  because they are written with no script running and a record without a
  frame is invalid. The two of a stop in another document name that document's
  frame. Only when that document is no longer shown, and so has no frame, do
  they name the selected one's.
- **The command deadline is stamped at accept time**, as the socket section
  says.
- **Nothing is created without the switch**: no agent, no observer, no
  inspector session, no breakpoint table, no lease and no socket, and no hot
  path gains a check.

## Events

Types 66 to 69 (category `runtime`, 12) record that the debugger acted,
never what it saw. They exist so a session shows when a page was stopped and
why. Bytes 0 to 79 are the shared stack summary of
[native debugger observation v1](native-debugger-observation-v1.md), with the
same states, so a `debugger_paused` record names the same scripts a request
stack would; a record emitted with no script running carries state
`no_script` and a zero digest. Every record names the selected document's
frame, taken from its frame token at selection rather than from whatever
context happens to be entered: attach, clear and breakpoint records are
written with no script running, and a record without a frame is one the
validator refuses and the broker counts invalid. Bytes 80 to 127 are the tail
below; unused bytes are zero. No record names a parent: the lease id joins a pause to its
resume, which is a stronger join because both records already hold it. No
function name, expression, value, property name, URL or condition is ever in
a record.

`debugger_attached` (80): `u8` phase (1 attach, 2 detach), `u8` clear reason
(0 none, 1 navigated, 2 released, 3 replaced, 4 peer lost, 5 idle), `u32`
breakpoints dropped at offset 4. An attach has reason 0 and drops nothing; a
detach names one of the five reasons. It is the one the state gives: when the
browser ends an authorization, it says why with the end of the agent's pipe. The
browser before #799 said nothing there, so its records have `peer_lost` for a
document that another one replaced, and can have it for a stopped page the
browser let go.

`debugger_paused` (80): `u8` reason (1 breakpoint, 2 exception, 3 step,
4 pause, 5 the page's own `debugger;` statement, 6 other: a cause of V8's own,
or a stop whose message could not be read; 7 to 9 are reserved for a later phase
and version 1 refuses them), `u8` flags (bit 0 the stack was
deeper than the bound), `u16` frames recorded (at most 1,024), `u16` async
frames (at most 32; the state can show more), `u64` lease id at offset 8, `u32` breakpoint id at
offset 16, which only a breakpoint pause carries. Reason 5 cannot occur while
quiet mode is on, except for the stop in another document that the v0.6.0
Brave mislabels, as [Live verification](#live-verification) describes. A stop in
another document has reason 6 and no frames, and the record names that document's
frame. A recording of the v0.6.1 Brave or an older one names the selected
document's there.

`debugger_resumed` (80): `u8` end (1 resume, 2 step, 3 release, 4 lease
expired, 5 authorization cleared, 6 a stop in another document of the same
context group that was ended at once, 7 a pause something else continued, a
DevTools window on the same isolate for instance), `u32` paused duration in
milliseconds at offset 4, `u64` lease id at offset 8. End 6 is rare: only the two
stops that are told wherever they are have it, as
[the limits](#what-this-is-not) say. A recording of the v0.6.1 Brave or an older
one has it for every stop beside the selected document, with the reason of that
stop. It carries a lease number that joins its two records. The browser process
is told of such a stop and keeps a deadline for it, as
[Browser requirements](#browser-requirements) says, but no client can name the
lease.

`debugger_breakpoint` (80): `u8` phase (1 set, 2 removed, 3 refused), `u8`
kind (1 line, 2 conditional, 3 logpoint), `u32` script id at offset 4 and
`u32` bound line at offset 8, and `u32` breakpoint id at offset 12, zero
exactly when the phase is refused.

Reads carry each record decoded as well as in hex: filtered and waiting
`get_events` pages add `debugger_observation` with these fields as `detail`,
the words above in place of the numbers, and the arguments of the
`get_request_stack` read that resolves its stack; `get_native_debugger` lists
them when its `type` names one of the four. They are no observations: the
reads and thread counts of the six observation types leave them out.

| Record | `detail` |
| --- | --- |
| `debugger_attached` | `phase` (`attach`, `detach`), `clear` (`navigated`, `released`, `replaced`, `peer_lost`, `idle`, or null on an attach), `breakpoints_dropped` |
| `debugger_paused` | `reason` (`breakpoint`, `exception`, `step`, `pause`, `debugger_statement`, `other`), `frames`, `frames_truncated`, `async_frames`, `lease_id`, `breakpoint_id` |
| `debugger_resumed` | `end` (`resume`, `step`, `release`, `expired`, `cleared`, `other_document`, `continued_elsewhere`), `paused_ms`, `lease_id` |
| `debugger_breakpoint` | `phase` (`set`, `removed`, `refused`), `kind` (`line`, `conditional`, `logpoint`), `script_id`, `line`, `breakpoint_id` |

Types 70 to 75 are reserved for this contract and unused in version 1.

## Validation

| Check | Covers |
| --- | --- |
| `apps/origin-trace-backend/src/native_debugger_pause/` tests (`tests.rs`, `engine/tests.rs`) | Framing, header and body agreement, every status the peer can reach, bounds, the real lease deadline, and the contract engine |
| `apps/origin-trace-backend/tests/native_debugger_pause.rs` | The HTTP routes against the contract peer: a conditional breakpoint, scopes read in pages, stepping, resume, navigation retiring a generation, lease expiry, a same-process iframe, an action naming a document that is not the selection, a condition the debugger cannot evaluate, a breakpoint by URL, an object of a million rows, replacing a selection while paused, the whole client going away mid-pause, a peer that stops answering, and the disabled path |
| `apps/origin-trace-backend/tests/mcp_stdio/native_debugger.rs` | The projection, the thirteen actions it offers and the four it deliberately does not, the tools hidden without `--allow-effects`, and that no page value or page-derived name reaches the model below `--allow-content`, including the raw-flag path that sets neither content flag |
| `tools/check-debugger-pause-ui.mjs` | The interface sections against the same shapes |
| `tests/debugger_observation_test.cpp` and `make debugger-observation-wire-check` | Event types 66 to 69 against the core record rules, the offline Python validator and the shipped UI poll model, including every clear and end reason and that a record without a frame is refused by the validator and counted invalid by the broker |
| `tools/check-agent-core.swift` | That a debugger tool result is kept in the in-app agent's transcript without its result body |

The browser half's source carries two host checks of its own, both run by
`make check`: `tests/debugger_pause_wire_test.cpp` checks the wire header it
compiles, and `make native-debugger-pause-compile` links the real host, agent
and session with a stand-in page, task runners and pipes and runs them on real
threads under the address and undefined-behaviour sanitizers: every way a
document goes in every state, stops that cannot be read, a page that does not
answer, commands that arrive in the middle of a script, breakpoints, and values.
`tools/check-native-v8-runtime.py` runs the V8 half in the pinned V8:
`test-reb-inspector-pages` reads objects, and `test-reb-inspector-stops` has a
selected document, a busy one beside it and one of another tab. The stand-in page is not
Blink, so none of this is evidence that a Brave build works; the live checks
below are what show that one does.

## Live verification

A development build of 2026-12-23 ran the `pausing` session of
[paired release](../docs/development/paired-release.md): 29 of its 31 cases
passed. Six pauses of a page with a busy same-process iframe never landed. The
browser of that build let V8 stop anywhere in the process and asked again after
each stop in the iframe, whose 10 ms timer then took the next request too; the
page's own 40 ms timer never did, and the store got more than 4,000 records of
stops that were none. V8 now asks first, as **V8 is told whose code may stop**
says. That has passed the checks above and has not been run live yet. The other
case expected the text of an Error without its class.

What follows was seen in the builds before it.

Run on 2026-12-13 against the v0.6.0 Brave (source `5d0a7972`, which
includes the browser half), each in an isolated session started through
`reb-api mcp --permission full` with `native_debugger`, a fresh profile,
`localhost_only` and an owned fixture on 127.0.0.1. No process outlived a
session.

- `select_document` without `confirm_pause` is refused by the schema; with it
  every reply carries `Debugger active (detectable)`.
- `pause`; a conditional breakpoint that bound one column in, paused only when
  its condition held and showed the expected locals and block scope;
  `evaluate_on_frame`, including a throwing expression answered
  `evaluation_error`; `step_into`, `step_over`, `step_out` and `resume`; a
  step naming the previous lease answered `not_paused`; a logpoint that never
  paused, kept 0 hits and whose message the native Console read;
  `pause_on_exceptions uncaught`, which did not stop at a caught throw, and
  `all`, which did; `release_lease`; and a reload evaluated while paused, which
  cleared the authorization as `navigated` and made the old target
  `stale_document`. That reading was wrong about the page: on 2026-12-22 a
  reload, a navigation to another site and a closed tab while paused were each
  seen to crash the renderer, and the `navigated` came from the crash. The page
  now runs before its document goes.
- Selecting a same-process iframe disarmed the top document's conditional
  breakpoint and `all` exception mode; selecting the top document again
  found nothing armed, and the `debugger_attached` records alternate between
  the two frames.
- Without the experiment the state is `browser_debugger_unsupported`, an
  action is `503` with nothing sent, and Brave is started without the switch.
- Quiet mode on: the page's own `debugger;` never paused. Quiet mode off: it
  paused with `debugger_statement`. An unattended pause ended after 60.3 s
  with the lease `expired`, and 310 s with no command cleared the
  authorization as `idle`.
- An endless loop in `evaluate_on_frame` was terminated and answered after
  0.21 s with the page still paused.
- Same-process iframes: with one child selected, its sibling's own
  `debugger;` stopped the thread 321 times and each stop was ended at once
  (end 6, 0 to 3 ms) with nothing reported; it now stops nothing. An action naming another document
  was `not_authorized`. Removing the selected iframe from inside
  `evaluate_on_frame` lost that reply (the backend answered
  `command_outcome_unknown` after its exchange deadline) and cleared the
  authorization as `navigated`, with nothing left paused; a breakpoint
  condition that removed its own frame did the same. The top document paused
  normally afterwards. The reply is no longer lost: it holds the value and says
  that the document went.
- `pause` with a busy same-process iframe selected did not land in 6 s, twice:
  a pause request stops at the next JavaScript the renderer runs, which there
  was the parent's or sibling's, and that stop is not the selected document's,
  so it is ended at once as above. The request was gone with it. V8 now waits
  for the selected document. With quiet mode on,
  the v0.6.0 Brave recorded that stop's `debugger_paused` with reason 5,
  which the record layout above rules out: in that build `OnForeignPause` in
  `native_debugger_pause_session.cc` did not consult the pending pause
  request the way `OnPaused` does. In its recordings, a reason 5 record with
  0 frames that ends at once (end 6) right after a `pause` came from that
  request, not from the page. In the v0.6.1 Brave such a stop is reason 4: its
  live acceptance on 2026-12-22 recorded all six of them so.
- The Sources debugger sidebar, served by the session's backend and driven in
  a browser: Allow pausing, pause on exceptions, a conditional breakpoint and
  a logpoint from its form, the call stack and frame choice, scopes, a watch,
  the step controls, Pause and Release document, with the title bar label
  following each state.

`busy` and `expired` are the two statuses the contract peer cannot reach.
`busy` would need a command to arrive inside an inspector dispatch, which the
pinned V8's `DebugScope` prevents by postponing interrupts, and `expired`
needs the socket deadline to pass between the browser sending a command and
the renderer running it, which no client observes because the socket has
already reported the outcome unknown; the host check shows that such a command
does not run. Everything else in the status table is exercised.
