# Origin Trace reference

Origin Trace is the application a researcher reads a recorded session in. This
page says what each part of it does, what it reads and where its limits are,
one short section each, with a link to the page that has the detail:

- the [Origin Trace guide](../../apps/research-ui/README.md) for the controls;
- the [HTTP API](../../protocol/http-api.md) and the contracts under
  [`protocol/`](../../protocol/README.md) for the records and their exact bounds;
- [`SAFETY.md`](../../SAFETY.md) for authorization, capture and privacy.

## What it is

- It reads evidence that Brave's native probes recorded. It adds no script to a
  page, attaches no debugger to it and sends none of its requests again.
- Two things can act on a page, and only after an explicit choice: the
  [Console](#console-and-debugger), and the pausing debugger in a session that
  was started with that experiment.
- An observed link, a correlated one and an unknown one never look alike.
  Dropped events, refused records and gaps are counted and named, not hidden.
- Captured values go into the page as text, never as HTML.
- The interface talks to a local backend on loopback, and the backend reads the
  stores the event broker and the artifact receiver wrote. A failed read keeps
  the last valid evidence on screen and says so.

The Chrome DevTools Protocol tools of early versions (live breakpoints over CDP,
Memory, Request Interception, Repeater, Object Lab, Runtime Hooks, Automation
Recipes) were removed. Their designs are kept, marked **Retired**, in the
[documentation index](../README.md#versioned-feature-designs).

## Run it

| Command | What it opens |
| --- | --- |
| `make app` | Builds `build/Origin Trace.app` and opens it. It starts a live session with its own Brave Browser Development. |
| `make live` | The same capture from the repository, for development. |
| `make app-demo` | The app on deterministic sample evidence, without a session. |
| `make ui` | The interface alone, in a browser at `http://127.0.0.1:7319`. |

A session keeps request paths, queries, bodies, headers, cookies and Canvas
images whole by default. **Metadata only** in the start panel, or
`REB_CAPTURE_REQUEST_CONTENT=0` and `REB_CAPTURE_CANVAS_IMAGES=0`, keeps none of
them: a request then has its host, method, status and timing, and its body's
length, type and SHA-256. A session has no size limit; the artifact receiver
stops storing when less than 4 GiB of disk would stay free, and names what it
could not keep.

A session runs until it is ended. `REB_CAPTURE_DURATION_SECONDS` sets a limit
for `make live` only. `REB_CAPTURE_CATEGORY_MASK` chooses the capture categories,
decimal or `0x` hexadecimal from 1 to 4095, all of them by default; any other
text is refused before a helper starts.

Quiet mode is on by default: a page's own `debugger;` statement does nothing.
That removes one signal. It is not a promise that a page cannot tell this
browser from another one.

The [guide](../../apps/research-ui/README.md#run) has the start panel, every
session option and its variable, the research profile, and how sessions are
opened again.

## Workspaces

The sidebar lists nine workspaces, in this order (⌘ or Ctrl with 1 to 9).

### Traffic

Every request of the session, from an index over the whole store, with tabs,
domains, resource types and a filter. A row's identity is the session, process
and sequence of its own start record; a URL or a time never stands in for it.
The detail has General, Headers, Payload, Preview, Response, Cookies, Initiator,
Timing, Signals and Evidence. A request without a kept body or header names the
reason. **Export…** writes a HAR of a request or of the list as filtered.

Signals is the [request signal profile](./request-signal-profile-v1.md): which
fingerprint surfaces were used before the request, by a recorded parent chain
(observed) or in the same page context (correlated). It never says that a
captured value went into the request.

### Sources

The scripts, Wasm modules and guest bytecode the page loaded or generated, as
the browser received them, each with its SHA-256. The editor finds, formats and
deobfuscates without changing the stored bytes, and never runs them. A Wasm
module also has a readable view, a graph, a comparison with another module and
an offline run of one function
([Wasm designs](../README.md#versioned-feature-designs)). **Debugger** opens the
[sidebar](#console-and-debugger).

### VM

Interpreters the analyzer found in stored scripts and modules, with their
handlers, their retained bytecode and the dispatches the engine performed. The
analysis runs in the backend, on stored evidence, never in the browser. It keeps
what it inferred, what it observed and what is unknown apart: a handler's
meaning is not guessed from an opcode number or from a missing sample
([detection](./anti-bot-vm-detection-v1.md),
[dynamic debug](./vm-dynamic-debug-v1.md),
[wire contract](../../protocol/vm-opcode-workspace-v2.md)).

### Fingerprinting

Calls and reads of Canvas, WebGL, Web Audio, device and layout, Permissions,
Storage, WebRTC and Runtime surfaces. The overview counts them and shows each
kept Canvas output; Activity lists every operation of the session, newest first.
Drawing arguments are not recorded, so a live Canvas output is never claimed to
be a faithful replay.

### Flow

Four linked panes: the graph of recorded call stacks, the control-flow graph of
a chosen Wasm function, the request's lineage, and the timeline of tracked calls
([Flow workspace](../../apps/research-ui/README.md#flow-workspace)). Lineage is
the [request origin trace](./request-origin-trace-v1.md): it starts at one exact
request record and walks back over at most 32 recorded links, with a named row
where a link is missing. It follows events, not the values of single fields.

### Backend

A guess at the site's hosting, servers, framework and third-party services, from
the captured traffic alone, with the evidence for each
([backend map](./backend-map-v1.md)).

### Collection

Request templates in folders, with variables. They are written by the
researcher, or copied from a request's method and URL. Nothing is sent from
here ([API Collection](./api-collection-v1.md)).

### Analyst

Saved scripts and notes. A script runs only when asked, in a separate restricted
process that sees a copy of the evidence chosen for it and has no file, network
or page access ([Local Analyst Workspace](./local-analyst-workspace-v1.md)).

### Tools

A chain of byte transforms, a JWT inspector and a Float32 comparison. Each runs
when asked, on what was pasted or sent there, and changes no evidence
([Decoder Tools](./decoder-tools-v1.md)).

## Beside the workspaces

- **Search** (⌘K) finds workspaces, actions, requests, files, findings and names
  ([command palette](../../apps/research-ui/README.md#command-palette)).
- **Notebook** keeps notes pinned to exact evidence.
- **Agent** asks a model about the session. It is off until data sharing is
  turned on in Settings, and its
  [permission level](../../apps/research-ui/README.md#permission-levels) decides
  what it may read.
- **Cross-references** lists what the selected request, file or function is
  linked to.
- **Back** and **Forward** return to the exact item that was open
  ([investigation navigation](./investigation-navigation-v1.md)).
- The status bar has the connection, the number of requests, what is missing,
  and for an ended session whether it is
  [complete](../../protocol/capture-completeness-v1.md).

Coding agents outside the app read the same session through `reb-api`
([local coding agents](../development/local-coding-agents.md)).

## Console and debugger

The Console runs a command in a disposable browser, or in one document of the
capture browser that the researcher selected and confirmed
([Native Console v4](../../protocol/native-console-v4.md)). It can change the
page it runs in, and its output is not evidence.

The debugger sidebar in Sources records what its watch rules match, without
stopping the page and without reading a value. A session started with **Pausing
debugger (experiment)** can also pause one confirmed document, step, and read
paused values. A page can notice that
([native debugger](./native-debugger-v1.md)).

## Stores and limits

| File | Written by | Read for |
| --- | --- | --- |
| `events.jsonl` | event broker | every event, one record of at most 4 KiB a line |
| `origin-trace.jsonl` | event broker | links between events |
| `request-signals.jsonl` | event broker | request signal profiles |
| `artifacts/` | artifact receiver | scripts, modules, bodies, headers, images |
| `artifacts/analysis/` | the analyzer | findings and opcode workspaces |

The page itself holds a window of the newest records: up to 5,000 network events
and 5,000 others, from the newest 64 MiB of the store. Lists that need the whole
session (Traffic, Activity, traces, the VM analysis) are answered by the backend
from indexes it keeps beside the stores, not from that window. An index is built
again when it is missing, damaged or from another version, and a reader that is
still behind says how far it is.

The backend takes the store paths as options: `--store`, `--trace-store`,
`--signal-store`, `--artifacts`, `--api-collection` and `--local-analyst`.
`--socket` names a running broker and makes the session live. It listens on
loopback only and refuses requests from another site.

Identifiers, times and sizes of 64 bits travel as decimal strings, so a script
never rounds one. Older records that hold them as numbers are still read when
the number is exact.
