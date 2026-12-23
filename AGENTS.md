# Reverse Engineering Browser - Agent Guide

This file is the authoritative operating contract for coding agents working in
this repository. The Makefile owns executable commands, subsystem READMEs own
local operating details, and versioned files under `protocol/` own wire and
storage contracts.

## Start every task here

1. Read `git status --short` and the relevant diff. Existing changes belong to
   the user unless proven otherwise. Never reset, clean, overwrite, or reformat
   unrelated work.
2. Read the nearest subsystem README, public contract, and relevant build
   wiring before editing. Use `rg` and `rg --files`, excluding
   `browser/worktree/`.
3. Classify the affected surface and load the matching repository skill:

   | Surface | Required skill |
   | --- | --- |
   | Any implementation handoff or validation failure | `reb-validation` |
   | Origin Trace UI, native app, packaging, assets, keyboard use, or visual behavior | `reb-ui-e2e` |
   | Brave maintenance, upstream refresh, bootstrap, pins, overlays, patches, or browser compilation | `reb-brave-verify` |

4. For bug fixes, reproduce the problem through the closest user-facing path
   before editing. Record the state, action, and visible or observable failure.
5. Make the smallest coherent change, validate it at the narrowest useful layer,
   then run the complete handoff gate.

Do not use the `no-mistakes` skill, remote gate, or alternate pipeline in this
repository. Use the repository skills under `.agents/skills/` and the commands
defined here.

## Mission and boundaries

Build a local-first browser research harness for authorized reverse
engineering. Connect low-level browser observations to a normalized evidence
timeline that a researcher can inspect and work backward from.

Authorization, capture, and privacy boundaries are defined in
[`SAFETY.md`](SAFETY.md). Apply them to every change in this repository.

Current project scope:

1. Dependency-free C++ event and queue foundations.
2. Event validation, correlation, evidence storage, and artifact transfer.
3. The native Origin Trace application and browser-only development UI.
4. Versioned contracts between probes, browser processes, services, and UI.
5. Tracked Brave integration overlays, patches, pins, and bootstrap tooling.

The only MCP surface is `reb-api mcp`. It projects `protocol/openapi.json`
operation IDs onto local stdio tools and calls the existing loopback HTTP API.
It adds no route, dependency, or second API. Do not add another MCP server.
The one tool that is not an operation is `start_live_session`, declared in
`x-reb-mcp.session_start`: no backend exists before a session starts, so it
runs the same launcher as `reb-api session start` and `make live`. It is
listed only with `--allow-session-start`, which requires `--allow-effects`.
When a session it started is over, the connection reads what that session stored
through an idle backend of its own over the same folder, which ends with the
connection.
`scripts/reb-api-mcp.sh` only resolves one explicit endpoint and execs that
command.
Effectful tools stay hidden unless `--allow-effects` is set. That flag is not
authorization, redaction, or permission to send captured data to a model.
`--permission read-only|ask|auto|full` names one of the in-app agent's four
levels in place of the individual flags, as `x-reb-mcp.permission` maps them.
Binary responses are refused before a request. No result is larger than the
inline limit: a list operation lowers its page until it fits and names the next
one, and any other answer is cut to its start and read on in parts. Every
result, page and part withholds captured content unless `--allow-content`
(implied by `full`) is set: source, bytecode, module bytes, disassembly, bodies,
header and cookie values and page text, in any form, including the numbers,
digests and previews they can be rebuilt from (`x-reb-mcp.withheld_content`).
`--omit-content` states that default. Each schema in `protocol/openapi.json`
says what its field is, so a new operation marks captured content
`x-reb-content: true`, and text of this program or of the caller
`x-reb-content: false`; `mcp_stdio::content_boundary` calls every tool below
Full access against planted secrets. Only `--allow-content` lists the content
reads and returns that content, in bounded pages, so that it goes to the
client's model provider. It also lets an analyst run name a selected artifact
and `compare_float32` read a stored one, since each reads it whole. The API
itself withholds credential header values, cookie values and the header blocks
and cookie lists that hold them unless a request passes the parameter
`x-reb-mcp.credential_values` declares, and no tool schema lets a model ask for
it. Page text in `get_browser_snapshot` follows the same rule through the
hidden `page_text` parameter (`x-reb-mcp.page_text`). One operation returns an
image: `get_browser_screenshot`, a content read that also needs
`--allow-session-start`, whose JPEG or PNG is checked against its declared
type, magic bytes and decoded size before it becomes an MCP image block
(`x-reb-mcp.image_results`); every other binary response is still refused.

## Repository ownership

```text
.agents/skills/         Task-specific validation workflows
.github/workflows/      Pull request checks and release builds
apps/                   Demos, producers, analysis tools, and Origin Trace
browser/config/         Pinned upstream Brave and Chromium revisions
browser/integration/    Tracked browser overlays, patches, and instructions
browser/worktree/       Ignored generated Brave and Chromium checkout
docs/architecture/      System design and diagrams
docs/product/           Roadmap, feature catalog, and versioned designs
include/reb/ and src/    Public C++ interfaces and implementations
protocol/               Versioned event, trace, storage, and command contracts
services/               Event broker, artifact receiver and recorder
tools/                  Offline validation, benchmark data, and analysis utilities
```

Ownership rules:

- This is the only project repository. Never stage or commit
  `browser/worktree/`; it is a reproducible upstream checkout.
- Put complete project-authored Brave files in
  `browser/integration/brave/overlay/` at their real `brave-core` relative
  paths. Put minimal upstream edits in ordered patches under
  `browser/integration/brave/patches/`.
- A browser change is incomplete until overlays and patches reproduce from the
  pinned revisions through the synchronization script.
- Project-written browser files start with the project MPL 2.0 header for the
  authors in `AUTHORS`, never a copied Brave, Chromium, or V8 header. The
  [integration guide](browser/integration/brave/README.md) has the exact text.
- Never edit generated files, generated checkouts, changelogs, or captured
  evidence unless the task explicitly targets that evidence.
- Keep product and architecture documents under `docs/`. Keep operating
  instructions beside their subsystem. Keep the root README focused on the
  product, setup, quality signals, repository map, and documentation routes.
- When moving documentation, update inbound links and remove obsolete copies.

## Architecture invariants

The intended evidence path is:

```text
native probe -> bounded renderer transport -> browser-process bridge
             -> event broker -> evidence store -> research UI
```

- Page JavaScript is never the authoritative probe layer.
- Renderer probes never write files, open harness sockets, call the UI, or wait
  for storage or analysis.
- The UI consumes normalized broker output and never instruments pages itself.
- Every cross-process record has an explicit version and fixed ownership.
- Preserve session, navigation, frame, execution context, artifact, event, and
  parent identifiers across boundaries.
- Keep capture separate from interpretation. Preserve raw evidence when an
  analyzer assigns or later revises meaning. What a replay of a recording writes
  is derived too: it never goes into the event store or a recording folder.
- Keep all services on localhost or user-only local transports. The exposure
  and threat-model policy is in [`SAFETY.md`](SAFETY.md).

## Hot-path and data rules

Browser probes run in sensitive execution paths. They must remain disabled by
default, allocation-free while inactive, bounded in memory and per-event work,
non-blocking, and observational unless a visibly enabled experiment authorizes
mutation. Two opt-in modes may block: in a session started with
`complete_recording` or `light_recording`, page threads wait for the recorder,
for a bounded time, instead of dropping a record
([contract](protocol/native-recording-stream-v1.md)).

Never lose evidence silently. A full queue must increment a visible drop
counter or emit a gap marker as soon as capacity returns. Verify disabled,
capacity, expiration, malformed-input, and sequence-gap behavior whenever a
change can affect those states.

Capture and privacy rules are defined in [`SAFETY.md`](SAFETY.md). Apply them
whenever a change can affect captured data.

## Engineering standards

### C++ and concurrency

- Use C++20 and the standard library unless a dependency has a clear
  architectural benefit.
- Prefer value types, RAII, fixed-width integers, and explicit ownership.
- Avoid exceptions and hidden allocation in probes and transports.
- State concurrent invariants in names and comments. Use acquire and
  release ordering only when the synchronization contract is documented.
- Keep public protocol structs trivially copyable and protect their ABI with
  `static_assert` checks.
- Format C++ with the repository `.clang-format` configuration.

### Origin Trace UI

- Make the evidence chain understandable before adding visual density.
- Every evidence row exposes time, source, category, operation, and correlation
  identifiers.
- Search and filters never mutate stored evidence. Captured values are inserted
  as text, never executable HTML.
- Cover loading, empty, disconnected, malformed-event, and sequence-gap states.
  Preserve the last understandable evidence when refresh fails.
- Verify keyboard use, visible focus, narrow layouts, scrolling, truncation,
  overlays, and selected state. Reject clipped controls, collisions, unexplained
  blank space, and unreadable relationships.
- `make app` is the normal macOS product path. `make ui` is only for browser
  development or when the native path is unavailable.
- Keep native assets under `apps/research-ui/macos/` and verify the packaged app
  loads them rather than source-tree paths.

### Scripts, contracts, and documentation

- Keep shell and Python entry points deterministic, non-interactive by default,
  and explicit about missing tools or partial results.
- Treat protocol schemas, public C++ structs, socket records, and evidence files
  as versioned compatibility boundaries. Update producers, consumers, build
  checks, and nearby documentation together.
- Document why a boundary or limit exists. Avoid comments and docs that merely
  restate the code.
- Prefer relative repository links and verify them after moving or renaming
  files.

## Change workflow

1. Reproduce or characterize the current behavior at the closest end-to-end
   boundary.
2. Inspect the relevant contract, producer, consumer, and build checks.
3. Implement the smallest architectural change that preserves the invariants
   above.
4. Verify success, failure, disabled behavior, and relevant limits through the
   available product path. Keep a separate test file only when it directly
   verifies compilation or build dependency behavior.
5. Update the nearest README or versioned design when ownership, operation, or
   user-visible behavior changes.
6. Review the final diff for unrelated edits, generated files, sensitive data,
   and accidental changes under `browser/worktree/`.

Do not mix unrelated cleanup into a feature change. If a pre-existing problem
blocks the task, report it with evidence instead of overwriting user work.

## Validation

Use `reb-validation` to select focused feedback while developing. Before
handing off any repository change, run the complete local gate:

```sh
make lint
make check
make e2e
make sanitize
git diff --check
```

For Origin Trace HTML, JavaScript, Swift, native packaging, application assets,
or user-visible behavior, also use `reb-ui-e2e` and run:

```sh
make app-build
codesign --verify --deep --strict "build/Origin Trace.app"
DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer make rendered-ui-check
```

`make rendered-ui-check` drives the packaged app with a hosted XCTest and needs
full Xcode. Point `DEVELOPER_DIR` at it for that command only; never change the
global Xcode selection with `xcode-select`. Inspect the screenshots it writes to
`build/rendered-ui-qa/screenshots/`.

For changes under `browser/integration/brave/`, browser pins, bootstrap, or
synchronization:

1. Inspect bootstrap or sync behavior as applicable.
2. Verify overlay destinations exist at the pinned revision.
3. Verify every patch preflights and applies cleanly.
4. Run `make brave-doctor` without changing global Xcode selection.
5. Run `make brave-probe-check` when the initialized toolchain is available.
6. Run `gn format --dry-run` for changed GN files and compile the affected
   target when full Xcode and Chromium tooling are installed.

For upstream refreshes and patch regeneration, use `reb-brave-verify` and its
maintenance reference. Keep the three pins coherent and prove ordered replay
on a disposable Brave-initialized baseline before reusing a working checkout.
For a complete build candidate, use the guarded
[`integrated build path`](docs/development/integrated-brave-build.md).

For faster repeated local Brave builds, follow
[`docs/development/fast-browser-builds.md`](docs/development/fast-browser-builds.md).
Keep the development output as a component build with Siso, use `sccache` with
symbols disabled when debugging is not required, and inspect
`sccache --show-stats` after a representative rebuild. Do not commit generated
`out/` files or the local compiler cache.

Never report an unavailable or skipped check as passing. State the exact
missing tool, first actionable failure, or dirty upstream condition.

## Definition of done and handoff

A change is complete only when:

- behavior works through the intended user-facing or system boundary;
- limits, drops, malformed input, disabled behavior, and privacy controls are
  verified where relevant;
- documentation and contracts match the implementation;
- no generated checkout, build output, sensitive capture, or unrelated user
  change is included;
- every available required check passes;
- each unavailable or skipped check has an exact reason.

In the final handoff, lead with what now works. List changed files by purpose,
report each required validation command as passed, failed, unavailable, or
skipped, and end with any remaining risk or the next concrete action.
