# Origin Trace

Origin Trace reads local event, trace, signal, and artifact stores. The macOS
application is the normal product path. The [Rust backend](../origin-trace-backend/)
serves browser development and native evidence sessions, with the same HTTP
contracts and tools. The native Brave broker, artifact receiver, probes, and
wire formats remain C++. See the [backend boundary](../../docs/architecture/origin-trace-backend-boundary.md).

Project-wide authorization, capture, and privacy policy is in
[SAFETY.md](../../SAFETY.md); this guide describes the product's current controls
and limits.

## Native-only capture

Origin Trace reads native evidence only. The packaged app starts a native live
session or opens a stored one, and every view is built from
broker events, retained artifacts and analyzer documents:

- **Traffic** lists native network events with exact session, process and
  sequence identities, linked origin traces and local exports.
- **Sources** shows retained artifacts, static facts, decoding and formatting;
  it never fetches or executes source. Its debugger sidebar shows native
  observation records without pausing the page, and drives the pausing
  debugger only in a session that turned on that experiment.
- **VM** shows analyzer findings, the opcode workspace, native Wasm dispatch and
  guest observations, the owned native fixture, static bytecode, packs and the
  opcode ledger.
- **Console** drives the native console against a disposable profile or an
  explicitly selected native document.
- **Collection**, **Analyst** and the notebook keep local authoring data that
  never sends requests.

The application does not launch, attach to or emulate a Chrome DevTools
Protocol debugger. Historical `cdp-attached` provenance labels and recorded
event schemas remain readable for old captures; they do not enable an
attachment or any live control. Words of the removed debugger (breakpoint,
call stack, step over and the like) appear only inside the debugger sidebar:
in its statement of the pausing availability `get_native_debugger` reports,
which is text and never a control, and in sections registered as presenting
that debugger (`native: 'pausing'`), whose every control stays disabled while
the backend reports it unsupported, as it does in every session that did not
turn on the pausing debugger experiment. `make native-only-check` and the rendered
suite check both.

The Findings **Native observations** tab displays native Wasm module offsets,
function indexes and unsigned selectors/default arms. These are physical Wasm
dispatch observations, not recovered guest-interpreter PCs or guest opcodes.
Guest rows interpreted through an explicit adapter appear beneath them with
their evidence identities. Native `call_indirect` rows follow, naming the
instruction, table, slot and the callee the entry held, or why there was none.
A slot is not a guest opcode. Host causality remains unproven.
`make native-only-check` (part of `make check`) enforces the native-only
contract and `make rendered-ui-check` verifies the rendered packaged app.

A failed VM analysis keeps the last valid evidence and displays the worker reason,
detail (`timeout`, `crash`, `spawn` or `protocol`), omitted-artifact count and retry
guidance as text. An unchanged-input retry reruns the worker.

The page reads the VM analysis only while something shows it: the VM workspace,
the Analyst with **VM analysis** ticked, or a search typed in the command
palette. A view that opens reads it at once. While it stays open in a growing
session, each poll that found new evidence reads it again, but never sooner than
ten times what the last read took, at most 30 seconds, so the page's cost does
not follow the capture rate. The end of the VM menu row says which part of the
session the findings hold for: **Whole session analyzed**, or **Analyzed up to**
the last time they held every stored record. While the backend is still
analyzing, the page shows the last analysis there is, or how far the first one
is, and asks again until an answer holds every record stored when it first
asked. Leaving the view ends the questions, not the analysis. An Analyst script
that takes the VM analysis waits for such an answer too.

## VM desktop workspace

The compact Analysis, Navigation, Search and Window menus invoke the existing
workspaces and handler navigation. An open menu, here and in Sources, takes the
arrow keys, Home and End, and Down on its closed trigger opens it. Escape closes
it and returns focus to the trigger. The toolbar keeps all eight workspace modes
directly accessible.

The Findings view uses compact docks: **Findings** holds what the analysis
found, **Handlers** lists the selected finding's retained handlers, the central
Handler listing drives the linked evidence inspector, and analysis tools use a
bottom tab strip.

Findings are ranked by how sure they are. A finding is strong when the analyzer
calls it a likely VM, when runtime samples show it running, or when a native
probe reported it. The rest are weak: they share some features with a VM, as
ordinary code can. They are not dropped. One line under the strong ones counts
them, says what they lack ("Score under 60, no runtime samples") and opens them;
a selected weak finding says the same about itself. The strong rows scroll above
that line and always end on a whole row, so no part of a row lies under it. In a
window too low for that the line scrolls with the rows. Opening the line keeps
the selected row in view where a weak row fits under it, and folding always
brings the selected row back into view. When every finding is weak,
the pane says that there is no likely VM and offers to show them, and the
shortcut that opens VM puts the keyboard on that line. A link, a palette result
or an exact response body that leads to a weak finding opens the fold by itself.

A row stands for one file: its name, how sure the finding is, its score, the
artifact it opens and how many copies of the same bytes were loaded. **Copy** in
the detail selects another copy. Files and copies with guest samples come first,
then those with any runtime sample, then the rest, each group in score order; the
first is the default. A copy without samples names up to three others that have
them, with a button that opens each.

The dock opens on the first panel that holds something for the finding, until
you choose one; panels with nothing for it are in italic. A finding without
handlers shows its detection evidence instead of empty panes. Execution, Static
bytecode, Contextual, Analysis packs and Opcode ledger read files of your own:
until they have them, each says so in one line and names the files.
While the analysis is still running the screen says so; it reports no findings
only after the analysis finished.
Findings list before the opcode workspace and its host links are read. Until
then Handlers and the Host event positions card say they are loading, and
the list and the finding's detail are `aria-busy`, rather than reporting no
handlers or no proven link; a failed read names the failure. A poll that
revalidates an unchanged workspace changes nothing on screen.
Symbols and the up/down toolbar navigate the same selection. The literal handler
filter matches retained source offsets, opcodes and labels; selecting a symbol
clears an excluding filter. Arrow keys, Home and End navigate visible listing
rows. No-match filters keep the selected evidence available and disable stepping.
Selecting a retained dispatch site or an entry of Handlers opens compact analysis
and reveals its handler at the evidence pane, without a clipped list fragment.
These docks expose existing evidence, not a native-code decompiler or editable
Ghidra project. The deterministic fixture remains explicitly opt-in.

### States

**States** shows what the guest VMs of a recorded page held at every step of
their runs, JavaScript and WebAssembly ones alike, and which value is the
position, the program, the registers, the stack and so on. How that is found,
and where it stops, is in
[the states of a guest VM](../../docs/product/vm-states-v1.md); the screen reads
`/api/recording/states` and works nothing out by itself.

It needs an ended session with a [light or complete
recording](../../docs/product/replay-tool-v1.md#a-light-recording), and the `reb-replay`
of the browser that recorded it. A release carries that one, and an app built from source
has none ([setting it up](../../docs/product/vm-states-v1.md#setting-it-up)). Without it,
without the dump of the browser's global beside it, and when the recording is of another
browser build, the screen says so before a start. **Find the
VMs** plays the recording again, offline, which runs the page's recorded code:
nothing starts before that click, and the words beside it say so. The screen then
shows how far the job is, with **Stop**. When there is nothing to show it names
the reason: no recording, a session still running, a missing `reb-replay`, a job
that failed, or a page without a VM. In the last case, which it only says when every
thread was searched, it lists every place that was looked at and why it is none, and any
of them can be followed anyway. When a VM is already there, **Find again** leaves it on the screen: a line above it says how a
search without a new VM ended, and a new VM opens by itself, also when the search ended
while another screen was open.

The bar picks the VM and says whether the replay matched the recording. A replay
that left it has a warning above everything else, and so has a VM of which only the
first steps were kept, with **Keep every step**. Three views share that VM:

- **Values** lists what the VM holds by role, with a picture of the whole run,
  how sure the role is, and why it was given. **This is the position** and
  **This is the program** overrule it; everything else is then worked out from
  that choice, until **Undo**. When the operation can be read at another place as
  well, **Read it the other way** does that. An example step shows an instruction
  and the value before and after it.
- **Program** lists the instructions by their place in the program, how often
  each ran, what it does, and the jumps between them. An interpreter that ran
  several programs has a choice of them. Choosing an instruction lists each
  time it ran, with the values it read and wrote, and how many runs its rule was
  checked on.
- **Steps** shows one step: what the VM held before the instruction there, with
  what is new marked against the step before, the last time at this place, or a
  pinned step. The chosen value can be followed back to where it came from and
  forward to where it goes. The arrow keys ← and → move a step, ⇧← and ⇧→ go to
  the last and next change of the chosen value, Home and End to the ends. **Copy
  state** puts the whole state on the clipboard as JSON.

An instruction whose rule was not worked out says so, or says only what the value
became (`gets`), and one whose rule may fit by chance says `maybe`. Lists hold runs of any length: only the rows in view are in the
page, and only the pages of steps around them are read.
`node tools/check-vm-states-ui.mjs` checks the screen over a small guest it runs
itself.

## Traffic identity and resource filters

Traffic rows come only from native network lifecycle events. A row's exact
identity is the session, process and sequence of its unique retained
`request_started` (or `request_initiated`) event plus its non-zero request ID;
URLs, hosts and timing never substitute for it. Rows whose events carry no
request ID stay visible but cannot open traces, signal profiles or Related VM
candidates. Native network metadata retains the method, URL or host and
lifecycle status only; the inspector states that headers and bodies were not
captured instead of showing empty panes. Content capture sessions add header
blocks and cookie lists, which the **Headers** and **Cookies** tabs show.

Traffic selection updates only the mounted rows and selection summary when the
snapshot, filters, ordering and read block are unchanged. Keyboard navigation
does not repeat search or sorting and does not rebuild rows or reset ledger
scrolling. A changed snapshot, filter, block or explicit refresh renders again. `node tools/check-traffic-selection-work.mjs` checks production
controller work and selection invariants. Add `--baseline-ref=<commit>` for a
reproducible authored 5,000-record before-and-after Node benchmark. Those
timings are not rendered browser or native-app latency; the Requests browser
gate separately exercises actual row keyboard selection.

## Command palette

⌘ K opens a search palette from anywhere, including text fields. Ctrl K opens
it everywhere except text fields, where macOS keeps Ctrl K for deleting to the
end of the line. **Search** at the top of the sidebar opens it too; the icon rail
shows it as an icon named Search with the shortcut in its tooltip. A modal
dialog keeps the keyboard, so the palette never opens over the notebook or the
export dialog, and ⌘ / Ctrl with a digit is ignored while it is open.

An empty query lists the nine workspaces and four actions: open or close the
Console, open the notebook, switch the theme, and collapse or expand the
sidebar. Typing also searches the session's requests, captured source files
(name, URL, kind and size) and every VM finding, weak ones included, and offers one
**Search all sources** entry that runs the Sources text search for the query.

Requests in the newest records match by method, host and path, status, type and
exact request identity. When the session holds older records, the same text is
also asked of the request index, which searches the method, full URL and status
of every stored request and takes the words of the
[Traffic filter](#traffic-columns-and-filters) (`domain:`, `method:`, `-word`).
Until it answers, the group says **Searching every stored request…** and the
status line counts results "so far". If it cannot answer, the group says that
only the newest requests were searched, and why. A number is matched against request and process IDs in the newest
records only, which the group says too. An older request opens in Traffic through
the same store read as its row.

Matching is a case-insensitive literal substring of a result's title or detail.
A title that starts with the query ranks first, then a word inside the title,
any title match, a detail that starts with it or has it at a word start, and any
detail match; ties keep their source order. Each group lists at most 50 results
and says how many more matched; the status line repeats it.

Arrow Up and Down move through the results and wrap, Home and End jump to the
first and last, and Enter or a click runs one. Escape, a click outside or ⌘ K
closes the palette and returns focus to where it was. A result runs the same
function as the control it stands for: workspaces and actions click their
sidebar entries, requests and files open through the exact-identity link (so
Back returns and a changed or ambiguous record is refused), rows without an
exact identity are selected the way a click on the row or Quick Open does, and
a VM finding is selected through its own list row. Captured titles and details
are inserted as text. Typing in the palette reads what the workspaces already
hold and the request index, one read at a time: newer text or closing the palette
stops it. The first text also reads the VM analysis, whose findings and handler
names join the results when it is there. It never captures or runs anything; only choosing **Search all sources**
reads retained artifact text, through Sources.

Other modules can add result groups through one registry:

```js
const remove = globalThis.RebCommandPalette?.addProvider({
  id: 'names',        // unique; registering the same id replaces the provider
  group: 'Names',     // group heading, at most 64 characters
  search(query) {     // answers at once and bounded
    return [{title: 'checkoutSignature', detail: 'cart.js:42', run() { /* open it */ }}];
  }
});
globalThis.RebCommandPalette?.open('checkout');   // optional initial query
```

`command_palette.js` loads before every other module, so `addProvider` is
available while any later script evaluates, before or after the palette is
mounted. `search` receives the trimmed query (1 to 256 characters) and is not
called for an empty query. Return an array of `{title, detail?, run}` with a
non-empty string title, an optional string detail and a function; the palette
keeps only results whose title or detail contains the query, so a superset is
fine, and ranks and caps them like the built-in groups. It scans at most 10,000
candidates per provider and says so when a list is longer.

A provider that reads an index returns `{items, more?, notes?, searching?}`
instead: `more` counts matches it did not list, `notes` are lines of text for its
group, and `searching: true` says that its answer is not complete. It gets
`search(query, {changed})` and calls `changed()` once its answer is there; the
palette then asks again for the same text and keeps the result the reader moved
to. An item with `matched: true` was matched by the provider and is kept even
when its text does not contain the query. An optional `stop()` runs when the
palette closes.

Malformed results are skipped and counted in the group. A provider that throws or
returns anything else shows a note in its own group, and the other groups are
unaffected. The palette closes and restores focus before `run` is called, and an
exception from `run` is logged without breaking the page. External groups follow
the built-in ones in registration order. `addProvider` throws a `TypeError` for
a malformed provider and returns a function that removes exactly that
registration. `node tools/check-command-palette.mjs` is run by
`make javascript-check` through the debugger check and exercises the registry,
key guards and the app's providers against the production code.

## Evidence chips

`evidence_chips.js` and `evidence_chips.css` hold the blocks every pane uses in
place of explanatory sentences: the one fact a researcher acts on is shown, and
its scope, meaning and raw reasons are one click or one focus away, never
removed. The script loads right after `command_palette.js` and installs nothing
until a block renders, so `globalThis.RebEvidenceChips` exists while any later
script evaluates; `evidence_models.js` defines the named-gap glossary there.

```js
const chips = globalThis.RebEvidenceChips;
chips.renderChips(container, [
  {key: 'drops', tone: 'loss', count: 3n, noun: ['record dropped', 'records dropped'], name: '3 records dropped in the stored capture',
    breakdown: {title: 'Records dropped', scope: 'stored capture', detail: 'One sentence.',
      reasons: [{token: 'native_wasm_dispatch_transport_unavailable', count: 2n}],
      actions: [{key: 'evidence', label: 'Show in Evidence', run: showEvidence}]}},
  {key: 'failed', tone: 'neutral', count: 2, noun: ['failed', 'failed'], pressed: false, run: toggleFailed},
  {key: 'connection', text: 'Live', tone: 'ok', dot: true, variant: 'ghost', facts: {title: 'Connection', rows: [['Broker', 'connected']]}}
]);
chips.renderNotice(element, {lead: 'Incomplete capture', chips: specs, actions, dismiss: {name, run}});
chips.reasonChip('native_wasm_dispatch_budget_incomplete');   // label, raw token, glossary meaning
chips.evidenceClassChip('observed');   // observed, declared, inferred, correlated or unknown
chips.limitsDisclosure(['Rows come from the newest 5,000 events.']);
chips.emptyState({title, reason, action: {label, run}, causes: [{text, applies}]});
chips.formatCount(75511n);   // '75,511' in English: the locale grouping
chips.formatEvidenceTime(ns);   // {text: '+12.345 s', title, exact}; timeElement and timeButton wrap it
```

- **Chips.** A chip is a counted noun (`280 records dropped`, `≥3 gaps` for a
  saturated lower bound) or its own text, in a tone: `loss` (recorded loss,
  the danger state), `limit` (a sampling or window limit, the warning state),
  `neutral` or `ok`. It opens a `breakdown` (title, scope, one-sentence detail,
  rows with counts, reason chips, a note and actions) or a `facts` list, runs
  an action with an optional `aria-pressed` state, or only shows its
  `description` tooltip. `renderChips` reconciles by key: a kept key is
  updated in place, so an open panel, its nodes and focus survive every poll,
  and a panel action always runs the newest callback. A breakdown row may name a
  `group`, whose rows stand under its heading, count in `times`, and carry `raw`,
  the name a developer looks for: its label then shows that name in a tooltip
  and copies it on a click. A panel never leaves the window; one taller than its
  room scrolls, fades at the edge it goes on past, and keeps its actions in view.
- **Reasons.** `defineReasons({token: {label, meaning, kind}})` adds glossary
  entries (kind is loss, limit, policy or state). A reason chip shows the label
  and the monospace token, its tooltip is the meaning, and a click copies the
  token. An undefined token still renders, as its own words. A breakdown
  reason may carry its own `label`, `meaning` and `kind`, which that chip uses
  in place of the glossary's: broker refusal reasons do, because tokens such
  as `type` and `reserved` are common words another reason could use.
- **Notices.** `renderNotice` draws one line: a lead, plain text, chips,
  actions at the end and an optional dismiss. It wraps only when its chips do
  not fit, so no count is cut off. Loading, disconnected and malformed states
  keep a sentence of their own kind and are never merged with gap chips.
- **Times.** Evidence times read relative to the store's first record: the
  session summary's `events.first_time_ns`, over the whole store, set with
  `setTimeOrigin(ns, 'store')`; until it answers, the earliest record read
  (`'records'`). A cleared or replaced store starts again. Rows show
  `+12.345 s`, `+2:05.345` or `+1:02:05.345`, truncated so a value never rounds
  into the next unit; the title names the origin and the exact monotonic ns,
  a details pane adds a **Monotonic (ns)** row, and a time button copies the
  exact value. `formatEvidenceDuration` reads spans in three significant
  digits (`32.1 ms`). The request index's `N.NNN ms` duration strings are a
  wire format (`formatMilliseconds`), not a display formatter.
- **Counts.** `formatCount` groups a number, a bigint or a uint64 decimal
  string in the reader's locale. Every count in the status bar, the notices
  and the chips uses it.
- **Accessibility.** Every chip is a button. A panel chip carries
  `aria-expanded` and `aria-controls`, and its panel is placed after it in the
  DOM, so Tab moves from the chip into the panel. Escape inside a panel or on
  its chip closes it and returns focus to the chip; a press outside or focus
  moving elsewhere closes it where focus is. At most one floating panel is
  open. A tooltip is a hidden description named by `aria-describedby`; it
  shows on keyboard focus or after a short hover, stays while the pointer is
  on it, and Escape hides it. Captured values are always inserted as text.

The status bar is five slots: the connection chip (Live, Stored, Ended,
Stopped, Degraded, Not responding, Offline or Malformed, or **No session**, the
one name the sidebar, the title bar and this chip give an empty window; its facts
list the session, backend, broker, artifact receiver, retained evidence and last
update), the request count, one gap chip, an ended session's completeness chip
and **Local only**, which is hidden while the session on screen has data
sharing on. Status texts say what happened and what it leaves the reader with;
the producer's reason name is beside the words in the breakdown, or in a tooltip.
The gap chip totals lost evidence, in the tone of the worst class. A sampling
budget counts times a limit filled and a filter is the session's own choice, so
neither is a lost record: both are named beside the total (`14 gaps · some steps
skipped`), and alone they read **Some steps skipped**. A single class says what
it counts (`3 records dropped`, `VM steps skipped 2 times`), and zero gaps draws
no chip. Its breakdown, **What is missing**, has one row per class, losses first,
with its scope, meaning and reasons, says when a dropped record can also be a
missing record number and that skipped steps are not in the total, and offers
**Show in Evidence**, which opens Evidence's Coverage & gaps. The Traffic and VM
gap lines are notices of one chip per class plus their limits (`newest 5,000
events` before the request index answers, `newest 64 MiB` before the event
index catches up) and Traffic's `N failed` chip, which is the Failed filter.
A line leads with **Incomplete capture** and the loss tone when any class is
loss, and with **Capture limits** and the limit tone otherwise. A dismissed line stays hidden for the session until a class it did not hold
appears; the status bar keeps every count meanwhile.
An ended live session also shows its completeness verdict, read once from
`GET /api/session/completeness` (the contract is
[`capture-completeness-v1`](../../protocol/capture-completeness-v1.md)): **Capture
complete** (ok tone, also for a session whose only omissions were left out on
purpose, such as the browser-internal and extension traffic that are off by
default), **Not proven complete** (limit tone) or **Capture incomplete** (loss
tone). A session with named exclusions is whole and is worded and toned as
whole, never as a warning; its chip's accessible name says that what was left
out is listed in its panel, one click away. The backend decides; the chip only
words it. Its panel says in a sentence what the word means and lists what is
missing or left out, one row per cause, under up to three headings: **Missing**,
**Not proven** and **Left out on purpose**, so the tone is never the only
channel. A row says in plain words what happened, with the cause's exact count
and what it means as text; the cause's code and the backend's own message are the
label's tooltip, and a click copies the code (`COMPLETENESS_CAUSES` in
`evidence_models.js` holds the words, and `tools/check-completeness-footer.mjs`
fails when the contract has a code it lacks). The backend names each lost reason
as a cause of its own; here they are one row per gap class, in the words of the
gap chip beside it. What was left out on purpose carries no warning tone. A
session started as a complete recording adds its own rows: **The recording is not
whole** (the verifier's reasons and counts, and the browser's recording gap
events, in one row), under **Not proven** a recording not checked yet, never
checked, of another session or whose check is out of date or not readable, and
under **Left out on purpose** the browser's own pages. A complete recording that
is whole adds no row, only the chip's note that the decoder was not run. Every
cause is listed. When the answer did not read the stored files
back, its qualifier is the panel's note. In the packaged app the stored window (`reb://`) sends this read, and the
session summary the page also reads, to the bundled backend
(`StoredEvidenceBackend.getRoutes`), which finds the session folder's stop
records and capture configuration from the stores the app starts it with
(`tools/check-stored-evidence-backend.swift` proves a folder that holds them
reads complete and one that does not reads unproven). While the backend's event index has not
caught up with the store, it answers only with the cause `index_behind`, which is
not a verdict: the chip keeps saying **Checking completeness…** and the read is
made again after 2 seconds until that cause is gone, and the verdict that follows
is the one kept. A read that fails draws **Completeness
not read** in the neutral tone, never a verdict, and is tried again after 30
seconds; a session that is not ended, or is stored evidence with no live
session, shows no chip and reads nothing, and leaving an ended session clears
it.
`node tools/check-evidence-chips.mjs` and `node tools/check-completeness-footer.mjs`
(run by `make javascript-check`) exercise the chip blocks and the verdict chip in
a LinkeDOM document, and the rendered suite drives the status bar, the gap chip
and the ended session's completeness chip from the keyboard in the packaged app.

## Connected investigations

Every workspace is a direct sidebar entry; none waits behind a menu. A
sidebar choice keeps keyboard focus on that entry, while linked Back/Forward
keeps its existing destination-focus restoration. A refused link leaves the
current workspace intact. **Back to** the previous screen, in the bar above the
workspace, is the one way back: a screen's own head has no second one.

Escape that nothing closer used closes what is open around the workspace:
**History**, the Agent dock, Cross-references or the Console. The one that has
the keyboard goes first, then the one that had it last, so it also works after
Tab has left the pane, and the keyboard then stays where it is. A text field
outside the pane keeps the key.

Cross-workspace navigation uses one in-memory Back/Forward trail (at most 24
stops). Alt+Left and Alt+Right work outside editors; visible controls remain
available. Returns validate the exact retained session/event or artifact/hash,
restore selected request/trace/source or Evidence record and visible pane,
original range, focus and bounded pane
scroll positions, and leave owner-managed drafts in place. Expired or ambiguous
links remain visible and do not switch to similarly named evidence. Sources
returns wait for an evicted preview to finish rendering before restoring pane
scroll and focus. Newer interaction cancels that delayed restoration. An evicted
WASM inspection shows an explicit **Retry inspection** action; Back/Forward and
later catalog refreshes do not silently rerun the analysis.
On phones, an open **History** uses a full-width row below Back/Forward;
long explanations stay in the bounded navigation scroller above the workspace.

A captured request opens its recorded lineage in Flow using its exact session,
process and sequence identity. Reused IDs in other sessions cannot supply its
trace; unsafe numeric identities and ambiguous rows are rejected. **Open retained source** uses
that step's session and artifact identity. A Facts **Original bytes** link
verifies complete retained UTF-8 bytes and SHA-256; **Decode range** copies those
exact bytes, of any length, into Decoder. **Open original evidence** retains the
source identity and half-open byte range. Evidence field handoffs distinguish
selected string bytes from unavailable raw HTTP offsets.
Evidence source links use the selected native record’s exact retained artifact
identity. Back restores both observation-list and record-inspector scroll, the
visible trigger and current scope/search without selecting package exports.
Replacing an existing Decoder draft requires confirmation. Input edits mark its
prior origin stale. Navigation never transforms, sends, captures or executes.

The explicit Collection copy action saves only method and a query-free URL
after exact request identity and Collection draft checks. A confirmed recipe ID
is a copied template, never captured evidence; no request is sent.

Console URL links open a bounded, explicitly unverified source search. The
separate disposable browser is not assigned a captured-artifact identity, and
Console line offsets are never applied to search candidates. Host-and-time
matches likewise cannot become exact captured trace links, request-specific
signal profiles, or request-filtered VM candidates.
See [Investigation navigation v1](../../docs/product/investigation-navigation-v1.md)
for the identity boundary, retained limits and integration points.

## Cross-references

The cross-references button at the right end of the title bar, or X outside a
text field, opens a dock on the right that follows the current selection: a request in Traffic, a source in
Sources (or one Wasm inspection row, by click or by moving to its gutter from
the keyboard), a
handler in VM, or an API call in Fingerprinting. It lists the evidence pointing
at that selection and the evidence it points at, using only recorded links:
request initiator and lifecycle, parent events, host links from retained dispatch
samples, artifact creators, and Wasm import, export and direct-call uses. A
missing link is a gap row with its reason; no caller is inferred. The first line
names the target and shows `0 in · 2 out`, the filter matches only names already
on the rows, and the In and Out pills show or hide each direction. Each row
carries its kind and sequence or artifact identifier; selecting one shows its full
name, source and correlation identifiers below the list, so a truncated value
stays readable.

Arrow keys move through rows, Enter or double-click opens the existing row in
Traffic, Sources, Fingerprinting or Evidence, `/` focuses the filter, and Escape
closes the dock and returns focus to where it came from, also after Tab has left
the dock ([Escape](#connected-investigations)). A record that opens in Evidence can be
anywhere in the stored session: the dock says that it is looking, the workspace
changes only once that exact record is found, and the dock keeps the selection
the reference belongs to. If the record is missing, duplicated or cannot be read,
the dock says so and nothing opens. Drag the gap to the dock's left to widen
it (see [Pane sizes](#pane-sizes)). Below 1000 px the dock covers the workspace
edge instead of squeezing it. The dock queries [`/api/xrefs`](../../protocol/http-api.md#cross-references)
once per selection, debounces selection changes, and aborts stale requests.
Only visible rows are mounted, and at most a few nearby pages stay in memory; the
rest are refetched as the list scrolls. Closing the dock drops the results and
stops its timers. The app's stored-evidence window sends the read to its bundled
backend; a window with no backend, a page opened as a file, says so instead of
listing nothing.

## Debugger sidebar

**Debugger** in the Sources toolbar opens a sidebar in the column Details uses,
so opening one closes the other; below a 1,112 px window it overlays the editor
as Details does. It is phase 1 of [native debugger v1](../../docs/product/native-debugger-v1.md):
native observation records that never pause the page, read from
`get_native_debugger` ([native debugger observation v1](../../protocol/native-debugger-observation-v1.md)).
The header says "Observes, never pauses", or "Pausing debugger on" in a
session that turned on the pausing debugger experiment
([below](#pausing-debugger-experiment)). One status line below it gives a
dot and a word for the state (**Live**, **Not capturing** in a stored, ended
or stopped session, **Stored evidence**, **Reading…**,
**Disconnected:**, **Not answered:** or **Malformed answer:** with the reason,
or that no backend serves the window) and the time of the last read; its
tooltip says how often it reads. Only a change of state is announced, never
the time of each read or the interval. In a live window, while it is open and
Sources is showing, it reads every 2 seconds, or four times as long as the
last read took, up to 30 seconds. The stored-evidence window (`reb://`)
answers the same reads from its fixed store, so it reads once when opened and
again only on **Read again**; its reads wait up to 45 seconds, since the
bundled backend may take 15 seconds to start before it scans the newest
64 MiB. A window without a backend (`file:`) sends
nothing and says it cannot read. Closed or behind another workspace, the
sidebar runs no timer and sends nothing. One read is in flight at a time: a
newer read, closing, leaving Sources or a cleared or replaced store aborts it.
A failed or malformed read keeps the last state, marks each section "last
read" and dims it, and the status line says why.

The sections scroll as one pane. An open section's title stays at the top of
the pane while its content scrolls under it, so a list is never seen without
its title. A list is as tall as its rows up to a cap that follows the
window's height, and it ends on a whole row: the row edge nearest the cap, or
its last row when the cap would cut only a few pixels. A thin shade marks the
edge that more rows lie past, within the rows' padding, never over their
text. Each section is a collapsible pane:

- **Threads**, the Threads view, one line per thread in three groups: Console
  documents (top, child and out-of-process frames, as the Console listing
  derives them, tagged `top`, `child` or `OOPIF`), observed frames (the
  session, renderer and frame of every valid observation record in the event
  store, from the event index, with the origin of a retained document of that
  exact frame when there is one) and workers that started requests. A row
  gives the thread's origin or name, its identifiers (`F` frame, `P` renderer
  process, `ctx` execution context, `doc` Console document) and its activity:
  its record count, its request count, or **armed** or **Console**. An
  identifier over eight digits shows its last six, and a long origin is cut
  before the identifiers are. Its
  tooltip, and the fields below the list for the selected thread, give its
  kind, origin, frame, process and state in full. One line below says the
  Console's state and, while the event index catches up, how much of the store
  it has indexed. Arrow keys, Home, End and the Page keys move through the
  list, and Enter, Space, a click or a double-click selects or clears a
  thread once. An observed frame scopes Observations and the Sources tree to
  that exact session and frame, and both say so. A Console document scopes
  only Watch rules, because it carries no native frame ID; a worker scopes
  nothing, because rules match only a document's main thread and compiled
  worker scripts carry frame 0.
- **Watch rules**: what the renderer confirmed armed, rule by rule, with the
  rules that are off named on one line. With nothing armed it says **No rules
  armed** and, without a live Console connection, offers **Open Console**,
  which opens the Console on its connection settings; its tooltip says how
  rules arm. An armed set's heading names its Console document and says in a
  few words what it cannot observe (`main thread only`, and whether
  navigation clears it or it is kept); its tooltip says it in full. When the
  Console is connected to a live capture document, selected and confirmed in
  the Console as before, one form, drawn for that document and naming it on
  its button, arms request rules (an optional method, then URL text), event
  types, timers, CSP violations and exceptions there through that
  connection's `watch` command, or clears them with `unwatch`. When the
  Console holds another document by the time the form is submitted, nothing
  is sent, the section says so, and the form is drawn again for the new
  document. Arming replaces the set and keeps the DOM rules the Console armed
  on the same document. A set the page refuses leaves nothing armed; one that
  was not confirmed, as while another window runs a Console command, says why,
  and the armed set above it is read again. Nothing is retried. The form says what a rule cannot observe, because a wait for it
  would then find nothing with nothing missing: only the main thread of armed
  documents records, never their workers or other documents, and this
  document's navigation clears its rules. **Keep for every later** *origin
  frame kind* **document**, which names this document's origin and frame
  kind, also keeps the rules other than DOM ones for every later such
  document, in any tab: each one is armed from its first script, so a reload
  is observed while it loads, but documents that are already open are not
  armed. The armed set names the kept origin and frame kind and lists the
  kept rules, and Clear rules forgets them, even after this document
  navigated.
- **Observations**: one line of controls, then the newest records, 128 at a
  time and up to 4,096 with **Show older records**. The kind menu (All kinds,
  Requests, Listeners, Timers, CSP, Exceptions, DOM) names each kind's record
  count in scope from the event index, with `+` while the index catches up;
  while an observed frame is selected, a **Frame** *N* **×** chip beside it
  lists every frame again. Malformed records, an earlier build's
  `debugger_observation_budget` gap, store sequence gaps, a read that stopped
  at its budget, a failed older read and dropped rows are short flags above
  the list, each with its detail in its tooltip and for assistive readers;
  none is left out. An empty list says that no record exists only when the
  whole store was read, and otherwise how much was read. Each row is two
  lines: the kind and what happened, then its time from its session's first
  record (`+M:SS.mmm`, from `time_origins`; the exact monotonic time is in the
  row's tooltip and its details), its category, and its correlation
  identifiers (`P` renderer process, `F` frame, `#` sequence, `R` request).
  The row the pointer or the keyboard is on shows **↵ Open**, what Enter does.
  Choosing a row (a click, or the arrow keys) marks it at once, brings its
  details into view, and again once its positions resolve, lists every
  identifier and resolves its own frame (listener, timer callback or throw
  site) and its stack with `get_request_stack`. Enter or **Open …** opens that
  position in Sources; a watched request opens its Traffic row on the
  Initiator tab through Traffic's own row selection, after locating it in the
  request index when it is outside the block Traffic holds. Its link says it
  is working. A newer click, choosing another record, the kind menu, **Show
  newest**, closing the record's details or the sidebar, and leaving Sources
  (even when the researcher comes back before the lookup answers) each cancel
  it, and a cancelled lookup never switches to Traffic. Until the researcher
  has a place, the list follows the newest page. Once a row is selected, the
  list is scrolled from its top or older pages are loaded, the rows are kept:
  each read adds the records written since, reading at most two more pages to
  reach them, and keeps the scroll position and selection. When more was
  written than that, the list stays as it is, says how much newer data it
  does not hold (the byte span is in the tooltip), and **Show newest**
  returns to the newest page. Past 4,096 rows the oldest are dropped, and a
  flag says how many. A failed read changes neither the rows nor their notes.
  The list is as tall as its rows up to a cap.
  Traffic's **Show in debugger** on a watched request calls
  `RebDebuggerSidebar.showObservation`: the sidebar opens on the Requests
  kind, clears an observed-frame scope that would hide the record, and once a
  read made after the ask holds it, chooses that row, scrolls the list to the
  top of the pane with its details below and moves focus to the list. A record
  that read does not hold is named above the list and stays asked for:
  **Show older records** reads older pages, and the record is chosen when its
  page arrives. Like a Traffic lookup, the ask ends when the researcher moves
  on: another row, a kind or thread, **Show newest**, closing the sidebar,
  leaving Sources or a replaced store. Focus moves to the list only if it is
  still where it was when asked; a file, Find or the Watch form picked
  meanwhile keeps it, and the record is still chosen.
- **Pausing**: one short statement of the availability `get_native_debugger`
  reports, with the reason, policy, experiment flag, pause lease and whether a
  page can detect the debugger listed below it. **Available** means this
  session turned on the experiment and its browser answers; **Off** means the
  session did not turn it on, so nothing is attached or paused; and
  **Unavailable** means it did, but the browser's debugger did not answer.
  The statement itself offers no control. When sections registered with
  `native: 'pausing'` exist, the statement names them: available, their
  controls are there; otherwise those controls stay disabled, and each of
  those sections says in one line why.

Threads and Observations mount only the rows in view, and captured names such
as event types and hosts are inserted as text.

### Pausing debugger (experiment)

`debugger_pause.js` registers five `native: 'pausing'` sections after the
Pausing statement, following
[native debugger pause v1](../../protocol/native-debugger-pause-v1.md). They
act only in a session started with **Pausing debugger (experiment)** in the
start panel's Advanced options (`REB_NATIVE_DEBUGGER=1` for `make live`).
For that session the title bar shows **Pausing debugger on**, read from
`/api/session/context` (asked again every 2 seconds until it answers, and
nothing shown before), and then follows `get_native_debugger` every
2 seconds: the state's own "Debugger active (detectable)" once a document is
selected, **Page paused (detectable)** in red while a page is stopped, and
dimmed when a read fails. Other sessions never show it.

- **Pause** lists the documents the Console sees, each with **Allow
  pausing**, which says first that pausing changes the page's timing and that
  the page can detect it. Nothing can stop a page until one is allowed. Once
  a document is selected it shows that document and its generation, what
  quiet mode does to the page's own `debugger;`, the three exception modes
  (**None**, **Uncaught**, **All**), **Pause**, **Release document**, the
  lease countdown while paused, and **Resume**, **Step over**, **Step into**
  and **Step out**. While a Pause waits for its document, the state says that
  the page stops at this document's next JavaScript, and **Cancel pause** takes
  the Pause back and keeps the breakpoints.
- **Breakpoints** lists the armed breakpoints with their hits and adds one
  from a form: script id, line, column, and **Line**, **Conditional** or
  **Logpoint** with its text (at most 1,024 UTF-8 bytes). A logpoint never
  pauses.
- **Call stack** lists the paused frames; choosing one sets the frame Scope
  and Watch read, and **Break here** adds a line breakpoint at that frame's
  position.
- **Scope** reads the chosen frame's scopes in pages and expands nested
  objects on demand, up to six levels.
- **Watch** evaluates expressions on the chosen frame while paused; a
  throwing expression shows its error.

Every value is captured page data inserted as text, held only while the
pause lasts and never stored. `tools/check-debugger-pause-ui.mjs` drives the
sections offline.

Sections come from one registry, so a later change adds its own; the pausing
debugger adds its sections here. Only `command_palette.js` and
`evidence_chips.js` load before `debugger_sidebar.js`, so `addSection` exists
while any later script evaluates:

```js
const remove = globalThis.RebDebuggerSidebar.addSection({
  id: 'breakpoints',     // 1 to 32 lowercase letters, digits or dashes; the same id replaces
  title: 'Breakpoints',  // the pane's summary, at most 64 characters
  order: 50,             // 50 and above: Threads 10, Watch rules 20, Observations 30, Pausing 40
  collapsed: false,      // optional: start collapsed
  native: 'pausing',     // required for a section of the pausing debugger
  summary(view) { return String(view.document?.breakpoints?.length ?? ''); },  // optional count
  render(body, view) { /* fill body from view; called after every read while the pane is open */ },
  release(body) { /* optional: drop rows and timers when collapsed or closed */ }
});
```

A registered section's body is padded to the section titles' edge; the
built-in sections run their lists edge to edge and pad their own lines.

`view` holds `status` (`loading`, `ready`, `disconnected`, `malformed` or
`unavailable`), `document` (the last valid `get_native_debugger` answer, or
null), `error`, `updatedAt`, the selected `thread`, `selectThread(thread)`,
`refresh()`, `repaint()` and `nativeSections()`. `refresh()` asks for a read
soon: from a render, or anything a render queued, it does nothing; while a
read is in flight it runs one more afterwards; otherwise it reads once a
second has passed since the last read started. `repaint()` renders again from
the last read without a read. A section whose `summary` throws keeps its
body, and one whose `render` throws shows the error in its own pane only.
`addSection` throws a `TypeError` for a malformed section and returns a
function that removes exactly that registration.

The contract for a later section, which `make native-only-check` and the
rendered suite enforce:

- A section of the pausing debugger sets `native: 'pausing'` (marked
  `data-debugger-native="pausing"`). Only such sections and the Pausing
  statement (`data-debugger-native="availability"`), and only inside
  `#debugger-sidebar`, may use the paused-state words (breakpoint, paused
  frame, call stack, step over, step into, resume); every other removed
  feature fails there too, and a marker anywhere else, or with another value,
  is a failure.
- While `view.document?.availability` is not `available`, and while
  `view.status` is not `ready`, every control in such a section is a form
  control (`button`, `input`, `select`, `textarea`) with `disabled` set.
  `aria-disabled` does not count, and a `details`, a `summary`, a link, a `tabindex`, an
  editable region or any element with a `role` other than `presentation` or
  `none` cannot be disabled, so none may appear then.
- `render` handles `view.document === null` (before the first read, and in a
  window without a backend).
- Ids other than the built-in `threads`, `watch-rules`, `observations` and
  `pausing`, which cannot be replaced, and an order of 50 or above, so the
  section follows the Pausing statement; `nativeSections()` lists it and the
  statement names it.
- Never call `view.refresh()` from inside `render`, directly or deferred; the
  sidebar reads on its own after every change it makes.

`make native-only-check` drives the production sidebar in DOM models
(`tools/check-native-only-ui.mjs`, and `tools/check-debugger-sidebar.mjs` with
real timers and a stub backend) and `test31DebuggerSidebar` drives it in the
packaged app.

## Backend map

**Backend** (⌘6) guesses the site's backend from the session's captured
traffic: hosting, CDN, proxies, server, framework, API layer, backend services
and third-party products ([Backend map v1](../../docs/product/backend-map-v1.md),
`get_backend_map`). It reads the map when the screen opens and on **Refresh**;
an unchanged session answers 304 and keeps the view, and a failed read keeps
the last map with a notice.

- **Stack** groups technologies as Site stack, Services the site uses and Vendor
  infrastructure. Each row shows its category, confidence, basis (`marker`,
  `convention`, `implied` or `declared`), party and captured tokens such as an
  edge region or version. The detail lists every signal with its hosts and the
  first and last citation; a citation opens its Traffic row, located through the
  request index when the loaded page does not hold it, scrolls the list to it
  and puts the keyboard on it.
- **Hosts & routes** lists contacted hosts with their role, then hosts that a
  policy, Link or CORS header or a body only named. A host's detail gives its
  methods, statuses, protocols, remote addresses with provider ranges, CORS
  header names and its route table with server-named templates. The table keeps
  its citations in view, one line each with the whole row identity in the tooltip,
  while its other columns scroll. The party filter
  applies here.
- The status line counts technologies, then requests, then hops: a redirected
  request is one request and one hop per response, and response headers are
  counted per hop.
- Up and Down move between rows of a list, and Left and Right between the tabs.
  Every captured name is inserted as text. **How this is guessed** gives the
  rule set's review date and the map's limitations.

Adding Backend made nine workspaces in the sidebar. Below a 620 px tall window
the collapsed rail uses tighter spacing so every entry and action stays inside
the 560 px minimum. The workbench shortcuts moved to ⌘7 (Collection), ⌘8
(Analyst) and ⌘9 (Tools).

## Local passive security report

The passive security report is an offline command for one saved exact-request
API response (`tools/report-passive-security.mjs`, library
`tools/passive-security.cjs`). It is not offered in the app. See
[Passive security report v1](../../docs/product/passive-security-report-v1.md)
for the schema, rules, bounds and commands.

## Traffic exports and copies

**Export…** in the Traffic toolbar saves the request index's HAR
(`export_requests_har`, see
[Request HAR export](../../protocol/http-api.md#request-har-export)): the
selected request, or the list as shown, with its filters, sort and the index
position it was read at, so rows indexed later are not added. Every hop is an
entry, redirects and failures included. **Raw** is the default and asks for
credential header and cookie values; **Credential values withheld** leaves
them out. A redacted copy is not offered: the backend withholds credentials but
does not rewrite URLs or bodies. The browser development UI downloads the
archive; the native app streams it from the backend to the file chosen in a
macOS Save panel without passing it through the page, and reports how many
entries it holds and how many of them lack something, such as a body the
capture did not keep. One request can also be copied to the clipboard.

The selection strip's **Copy**, a right-click on a row, or the context-menu key
or Shift+F10 on a focused row, opens the row menu: **Copy URL**, **Copy as
cURL**, **Copy as fetch** and **Export HAR…**. cURL and fetch are built from
the first hop of the row's HAR entry, with the headers and body the capture
kept, credentials included; pseudo-headers, Host, Content-Length, Connection
and Transfer-Encoding are left to the client. A header the page sent more than
once stays: a cURL command has a line for each, and a fetch call lists its
headers as pairs. The body arrives byte for byte:
for cURL, one that is not text, holds a NUL, CR or other control character, or
is too long for a shell argument is decoded from base64 by the shell; for fetch,
bytes that are not text go through `atob`. A body the page sent without a
content type stays without one. When the entry's `_reb.missing` names the
request's body, headers or URL, a notice opens and says so. Copying sends
nothing.

The same dialog converts a local introspection JSON file (`__schema` or
`data.__schema`, up to 1 MiB) to GraphQL SDL; duplicate keys, invalid UTF-8,
partial/error schemas and unsafe SDL literals are refused. Export never queries
an introspection endpoint or sends a request. SDL is a raw schema export:
descriptions and identifiers can be sensitive.

The dialog offers these two exports only; client projects are not an app export.
Saved `reb-network-request-v1` documents remain usable through offline
commands: `tools/export-captured-client.mjs` (client projects, see
[Client project v1](../../docs/product/client-project-v1.md)),
`tools/export-captured-har.mjs` and `tools/export-graphql-sdl.mjs`. They read
local files only and never send captured requests.
`node tools/check-captured-export-ui.mjs` exercises the dialog handlers with an
in-memory DOM, and `node tools/check-traffic-copy.mjs` runs each generated cURL
command and fetch call against a loopback server.

The app build checks the native save requests (`tools/check-har-save.swift`), and
`tools/check-origin-trace-package.mjs` saves a Traffic HAR from the bundled
backend through Apple's real Save panel (`tools/har-save-ui`): exact bytes,
Cancel, a refused second request, a folder that cannot be written, and a reload
while the panel is open. It opens app windows and needs a Mac that supports Xcode
UI testing. Overwriting a file is not exercised.

## Saved investigation notebook

Use **Notebook** in the sidebar to create a named local notebook, then **Pin
selected evidence** from a captured Source, a request selected in Traffic, or any
record selected in Evidence, such as a native network record or a Wasm
observation. Add a concise name and note and choose **Save pin**. Exact captured
source ranges are preserved when they came from verified original-byte navigation.
Pinning and reopening check the record in the newest window or, when it is older,
in the stored session, and an older one opens in the range that holds it. A
changed, missing, ambiguous or unreadable record stays explicit. Names can repeat
without confusing their scoped IDs.

Notebooks survive application reload as non-executable JSON scratchpads in the
existing Analyst library. The notebook opens as a side sheet beside the evidence
and clearly discloses its library-wide scope across sessions. Existing scripts and notes stay unchanged. Pins store reference
metadata and event fingerprints, never copied source/request/console content or
capture permissions. Typed notes may contain private information and remain local.
A save that the store refused says "Not saved" and why; one that got no answer says
that it could not be confirmed and asks for a reload before another save. Your
draft stays in both cases, also across that reload. See the [notebook contract](../../protocol/investigation-notebook-v1.md)
for bounds, identity semantics and validation coverage.

## Researcher names

Name what you have understood, as in a disassembler: a request as "session token
mint", a source as "obfuscated loader", a VM handler as `push_const`. Choose the
pencil in the Traffic request header, **Rename** in the Sources **More** menu or
**Rename** in the VM Selected handler pane, or press F2 on the focused or selected
request, source (tree row or tab) or handler (a row of the listing or of Handlers). The
inline editor saves on Enter, cancels on Escape or when focus leaves it, and an
empty name clears the name.

A name is your interpretation, not evidence. It appears in italic in the
researcher-name color beside the raw value, which stays visible: first in the
Traffic row's name cell and request header, in the Sources tree and file tab, in
**Open file** and Compare with (the module's own and in its picker), and
in the VM handler listing, Handlers and Selected handler. Traffic search and
the handler filter also match names. Names attach to exact identities only (the
request's root event and request ID, the artifact's session, ID, SHA-256 and size,
or the handler's finding, source artifact, listing key and source range), so an
item that merely shares a URL, file name or handler label never inherits a name,
and replaced or ambiguous evidence shows none.

Wasm functions are named by module SHA-256 and function index (imports
included), so a name follows identical module bytes into every session. Rename
one from **Inspect** (the pencil on a function, import, declaration or start
row), the **Graph** (**Rename** in its toolbar, or F2 on the graph or on a
highlighted **Functions** row) or a Flow graph Wasm card (**Rename** in Details,
or F2 with the card selected). F2 on a call row renames its callee, and on an
instruction or locals row the function containing it; the module file is still
renamed from its tree row, its tab or the toolbar. The name
then follows the Inspect listing (on headers and after call rows), the Graph
title and function list, the module comparison's rows, Flow cards and Details, Initiator frames and
cross-reference rows, beside `func N` and any import, export or name-section
name. Agents read the same names as `analyst_name` in every Wasm tool result.
These names have their own store, which several agents can write at once; a
name one saves appears here within the 2 s poll. See
[Wasm function names v1](../../protocol/wasm-function-names-v1.md) and
[Wasm annotations v1](../../protocol/wasm-annotations-v1.md).

### Comments

A function and each instruction can carry a researcher comment, the same ones
agents write. **Inspect** shows them after the row's text, the **Graph** lists
the drawn function's under its heading and marks commented rows, and
**Readable** shows the function's above the listing and an instruction's after
its line. An open view follows a comment an agent saves within the 2 s poll,
without reading the module again. Comments are inserted as text.

To edit one, press `;` on the row, line or selected block, use **Comment** (Graph
and Readable) or **Edit** (Graph list), or click a comment or the `;+` that
shows on an Inspect row under the pointer. The editor switches between the
function and the instruction, counts the 4,096-byte bound and saves with Ctrl or
⌘ Enter. Each save names the text it was read with: a comment changed meanwhile
is shown beside yours and replaced only when you save again, and a refused or
unconfirmed save keeps your text. Closing the editor keeps unsaved text for the
next time it opens on the same place, until the window closes.
`wasm_comments.js` and `wasm_comments.css` own this.

The other names survive relaunch in one non-executable `Evidence names.reb-names.json`
scratchpad in the Analyst library, written through the existing local Analyst
routes. Each save rereads the library first; a name changed elsewhere since you
opened the editor is shown to you instead of being overwritten. When the command
palette is available, its **Names** group finds named items and opens them
through the normal selection paths. See the
[names contract](../../docs/product/evidence-names-v1.md) for identities, bounds and
concurrency.

## Settings

**Origin Trace > Settings…** (⌘,) opens a native window
([`SettingsWindow.swift`](macos/SettingsWindow.swift)) with five toolbar panes,
chosen by click or ⌘1 to ⌘5. The last pane chosen is remembered, each pane
sizes the window to its content, and a pane taller than the screen scrolls.
The data sharing controls in the workspace open the Agents pane.

- **Capture**: the capture mode and every saved session option, the values the
  start panel starts from and a session started at launch uses. Under each one
  Settings says what it does, in the start panel's words, and names the
  environment variable that can hold it.
- **Agents**: **Share captured data with the agent's model provider**, off by
  default, which governs the in-app agent and future app integrations only; the
  agent dock's saved destination and permission level, shown read-only because
  the dock chooses them; what the agent sends once it is on; and **Connect a
  coding agent**. That gives the command for Claude Code or Codex, or the
  `mcpServers` configuration for another MCP client, at a chosen
  [permission level](../../docs/development/local-coding-agents.md#permission-levels),
  with what the level lets the agent read. It runs the bundled
  `OriginTraceAPI mcp` on the live session's endpoint file with
  `--require-live`; below Full access a live session must be running when the
  client starts it. Origin Trace never edits another app's configuration.
- **Browser**: the research profile, the mock Keychain and the Brave in use,
  shown read-only. They are launch settings: the start panel and Settings
  offer no Keychain choice, `REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1` stays the
  only route to the macOS Keychain, and an explicit `REB_BRAVE_BINARY` is used
  exactly. Below them, whether macOS grants **Accessibility** (snapshots,
  clicks and typing) and **Screen Recording** (screenshots), with a button for
  each System Settings page. macOS judges a permission on the process it holds
  responsible: these grants are Origin Trace's, which cover the sessions it
  starts. A session a coding agent starts itself is judged on that agent's app,
  which Origin Trace cannot check, and the pane says so. When another program
  started Origin Trace, the pane names it.
- **Storage**: the [recorded sessions](#storage) and the disk they take.
- **Appearance**: **System**, **Light** or **Dark** (the default), the same
  setting as **Appearance** at the foot of the sidebar. System follows macOS
  as it changes.

A new pane is a `SettingsPane` subclass in its own file, listed once in
`SettingsWindow.makePanes`.

Settings keeps two small versioned files under
`~/Library/Application Support/Origin Trace/`, both user-only (`0600`, written
atomically) and holding no key, token or captured value
([`Preferences.swift`](macos/Preferences.swift)):

| File | Holds | Other path |
| --- | --- | --- |
| `live-session-preferences-v1.json` | The capture mode and session options other than the per-session ones; the start panel saves here too | `REB_LIVE_SESSION_PREFERENCES` |
| `settings-v1.json` | `data_sharing`, and `appearance` when it is not Dark | `REB_SETTINGS_STORE` |

Provider keys stay in the macOS Keychain, and the dock's provider, payment and
level stay in `agent-preferences-v1.json`.

For each value a session starts with, the first of these that is set wins:

1. An explicit environment variable Origin Trace was opened with, such as
   `REB_NATIVE_QUIET_MODE=0` or `REB_CAPTURE_REQUEST_CONTENT=0`. It holds its
   setting for every session of that app run. The start panel shows it held
   and Settings disables it and names the variable. It is never saved, so the
   saved choice is unchanged for later runs.
2. The start panel's choice, for the session it starts.
3. The saved setting: what Settings saved, or the start panel's last Start.
4. The built-in default.

`REB_AUTOMATIC_CAPTURE_MODE` has a narrower reach, as its name says: it decides
the session started at launch or reopen, and the start panel only preselects
it, so Metadata only stays one choice away. Data sharing has no environment
variable and no start-panel option; only Settings sets it.

A change saved while a session runs applies when the next session starts, and
Settings says so while one runs. An open start panel takes a saved capture
change at once, but only the defaults that changed, and names them. Every
other choice made in the panel stays, so a Settings change to one option never
brings Content or another option back, and neither do its per-session choices
(Fresh profile, Shields filter lists, the pausing debugger and complete
recording), which Settings does not hold. A
dependent option stays off while the panel has its prerequisite off. A Start
sent before the panel saw the change is refused, so a session never starts
from values Settings replaced. `REB_NATIVE_WASM_CALL_INDIRECT=0` has no saved setting: it holds
call_indirect sampling off for the app run, and Settings names it beside
**Wasm dispatch sampling**. A file that exists but cannot be used (not
JSON, not version 1, or a value of the wrong type) falls back to the defaults.
Settings names the file and the reason, and the next change saves a valid
file. Appearance applies at once. Plain Tab reaches every control of a pane,
with its focus ring drawn whether or not the system's keyboard navigation
setting is on; ⌘1 to ⌘5 choose the pane, which the toolbar keeps outside the
Tab order. Space changes the focused control, and Escape or ⌘W closes the
window.

**Data sharing** governs the in-app agent and future app integrations: the
ways Origin Trace itself may send captured evidence to a model provider. Off,
the default, the in-app agent sends nothing: the dock says so and cannot turn
the agent on, and native refuses enabling it, model requests, CLI turns, model
lists, CLI sign-in checks, sign-in and tool calls
([`AgentBridge.swift`](macos/AgentBridge.swift)). On, each session still asks
before the agent turns on, and the [permission level](#permission-levels)
decides what it reads. Each session takes the saved setting when it starts:
turning sharing on applies from the next session. Turning it off applies at
once: a model request past the check but not yet sent never starts, a stream
in flight is closed, a ChatGPT sign-in waiting in the browser ends, a CLI model
list or sign-in check is killed, a CLI ends with every process it started, a
Grok session still checking its setup never starts, and the agent turns off
([`check-agent-sharing.swift`](../../tools/check-agent-sharing.swift) drives
each of these through the bridge). While the live session on screen shares,
the titlebar shows **Data sharing on**, and clicking it opens Settings; the
status bar's **Local only** mark is hidden until sharing is off again.

Data sharing does not gate `reb-api mcp`. Coding agents connected through
`scripts/reb-api-mcp.sh` follow their own `--permission` or `--allow-content`
flags, chosen for each connection, and send what those flags allow to their
own model provider. Settings says so beside the switch, and the dock's notice
says so while sharing is off.

### Storage

**Storage** ([`SettingsStoragePane.swift`](macos/SettingsStoragePane.swift),
[`SessionStorage.swift`](macos/SessionStorage.swift)) shows the sessions folder,
its size on disk, the free disk space and the reserve capture keeps free
(`REB_ARTIFACT_DISK_RESERVE_MIB`, or 4 GiB). Sizes are in binary units (KiB, MiB,
GiB) here, in the start panel and in the web view. Nothing is deleted automatically
and there is no retention timer.

A session in the list is a real folder in the sessions folder, named with the
launcher's session number, that holds `events.jsonl` or its broker lock.
Anything else, symbolic links included, is counted in the total size and never
listed or touched. That includes a session that has not started its broker yet.
Links inside a session are not followed. Rows sort largest or newest first;
listing and measuring run off the main thread, and the largest-first order
applies once every size is known. Each row shows:

- when the session started, its size on disk, and the capture mode its
  configuration recorded;
- **First page**, the host of the first main-frame request found in the first
  2 MiB of the event store, when there is one;
- **Status**: **Just started** for its first minute, when its locks are not
  probed because its writers are taking them, **In use** while another process
  holds one of them, **Open here**, **Lock unreadable**, **Events missing**, or
  else how it ended: the recording verifier's verdict, or whether the broker and receiver
  recorded a clean stop. A clean stop is not the
  [completeness verdict](../../protocol/capture-completeness-v1.md), which only
  the open session computes.

**Reveal in Finder** and **Open for Review** (the same route as Open Session)
act on the selection. **Move to Trash…** asks first, naming the count and size,
moves only ended sessions, and checks each again while holding its locks. It
never unlinks a file: a volume without a Trash refuses, and every session not
moved is named with the reason. Disk space is freed when the Trash is emptied.
[`check-session-storage.swift`](../../tools/check-session-storage.swift) runs
these rules against made-up session folders.

## In-app agent

The **Agent** dock (the button at the titlebar's right edge, or ⌘⇧A) puts Claude, ChatGPT or Grok
beside the evidence. It is closed by default, and the agent in it is off by
default. Turning it on is an explicit action for the current session, behind a
disclosure, and stops completely when it is turned off. It needs
[data sharing](#settings) on for the session: while it is off, the dock says so
and offers **Open Settings** instead.

The header is one row: **Agent**, a status chip with the running model and how
it is paid for (for example *Claude Opus 5.5 · API key*, or *Off*), a badge
with the running permission level (*Read only*, *Ask*, *Auto-approve* in amber
or *Full access* in red), and icon buttons for **New conversation**, a menu and
close. The menu holds **What leaves this Mac** (the disclosure and the account
details), **Change provider or model**, **Clear transcript** (behind a
confirmation), **Lower to** each level below the running one, **Raise
permission…** and **Turn off**; tool and token counts are in the menu and the
chip's tooltip.

- **Off**: a centered setup with one card per provider and its real readiness
  (a stored key, a ChatGPT sign-in, or what the CLI reported), the card's own
  **Add key**, **Sign in** or **Check again**, and **Turn on for this
  session**. A CLI is asked about its sign-in only when its card is chosen.
- **Consent**: what leaves the machine for the chosen provider and payment, and
  the **Permission** choice below, before anything starts.
- **On**: the conversation, with the composer card at the bottom. Its model
  button opens a picker grouped by provider; choosing another provider, payment
  or model turns the agent off and asks again, as doing it by hand does. Return
  sends and Shift+Return adds a line; during a turn Send becomes Stop and
  Return does nothing. The empty state offers suggestions that fill the
  composer without sending.
- **New conversation** enables the same provider, model, permission level and
  session again with an empty history. Earlier rows stay in the local
  transcript (**Show earlier rows**) unless **Clear transcript** deleted them.
- A tool call is one collapsed line with its state, arguments and result size.
  Click it or press Return or Space to see the arguments and the full result
  sent to the provider in a bounded, scrollable block; the block is drawn only
  while open. An action request is an amber card with **Deny** and **Allow
  once**, focused when it appears while the researcher is in the dock.

### Permission levels

One setting with four ordered levels, chosen in consent for this session. The
same names are used by `reb-api mcp --permission`, so a Claude Code or Codex
client connected through `scripts/reb-api-mcp.sh` can run at the same level
([local coding agents](../../docs/development/local-coding-agents.md#permission-levels)).

| Level | Tools the model gets | What a call needs | What leaves this Mac |
| --- | --- | --- | --- |
| **Read only** (default) | Structural reads | Nothing | Question, pins, structural results |
| **Ask for actions** | Reads and actions | **Allow once** per action | The same |
| **Auto-approve actions** | Reads and actions | Nothing; every call and result is in the transcript | The same |
| **Full access** | Also content reads (`get_artifact_text`, `search_artifact_text`, `search_wasm_inspection`, `get_websocket_message`, `get_recording_function_source`, `get_recording_values`, `export_requests_har`), offline runs of captured Wasm (`run_wasm_function`, `get_wasm_runs`, `get_wasm_run_memory`), store-path and draft reads, its own live sessions (`start_live_session`, `session_action`), and the browser tools on those sessions (`get_browser_tabs`, `get_browser_snapshot`, `get_browser_screenshot`, `browser_action`; this loop passes text, so a screenshot's image is named, not shown) | Nothing | Also source, Wasm bytes and disassembly, VM bytecode, request and response bodies, cookie values and credential headers, and every content field of results |

Below Full access the tool server omits captured content from every result,
and reads that return local store paths (`get_health`) or the researcher's own
drafts (Collection, Analyst workspace) are not offered. `get_artifact_content`
is never offered: Full access reads bytes as text pages instead.

- The default is Read only. Native saves the level last turned on or lowered
  to, Full access included, with the provider and the payment chosen for each
  provider, in `~/Library/Application Support/Origin Trace/agent-preferences-v1.json`
  (user-only; `REB_AGENT_PREFERENCES` names another absolute path), because the
  web view keeps no storage between app runs. The next consent, in this run or
  a later one, starts from that level; turning on still passes it. Only enable
  and lowering save a level; the page saves a provider and payment, never a
  level. No key, token or model text is saved there.
- Consent is the only confirmation. It lists the levels with the chosen one's
  line of text, then one box with what leaves the Mac. For Auto-approve and
  Full access that box is the plain-language warning; for Full access it lists
  exactly what more leaves the Mac and says that the agent's own sessions
  capture what the researcher's do in the app, request content and Canvas
  images included. Full access is the one consent for that: there is no
  second choice. The primary button names the level (**Turn on Full access**).
  At the normal window size the box and the button are in view together; at a
  short window, choosing a level scrolls them in.
- While the agent is on, the titlebar's Agent button carries a dot in the
  level's color (green, amber for Auto-approve actions, red for Full access)
  and names the level (**Agent, on at Full access**), so it shows with the
  dock closed.
- Native accepts only a known level (`AgentPermission.requested`) before it
  touches the running agent.
- **Lower to** applies at once and keeps the conversation: native filters the
  tools, the next tool call is decided at the lower level, the tool server
  restarts at it, and the graph's next model call gets the lower prompt. A CLI
  whose own tool server ran at Full access is ended and starts again at the
  lower level with the next question; a CLI kept running is told the new level
  in its next question.
- **Raise permission…** turns the agent off and opens consent with the next
  level chosen. **Stop** ends a turn and **Turn off** ends everything at every
  level.
- The system prompt has one paragraph per level (`AgentCore.swift`, matched by
  `agent-runtime/src/runtime.mjs`). Below Full access it says content stays on
  the Mac unless pinned; at Full access it says content read through tools goes
  to the provider, how to page through it, and whether sensitive capture
  options are allowed.

### Keys and subscriptions

The chosen provider card chooses how that provider is paid for: **API key**
(the researcher's own key in the Keychain) or **Subscription** (the
researcher's own plan). Grok has only the subscription.

| Provider | Subscription path | Loop | Where the login lives |
| --- | --- | --- | --- |
| ChatGPT | OpenAI token sharing: **Sign in** opens ChatGPT in the default browser | LangGraph, unchanged | Access and refresh tokens in the Keychain |
| Claude | The installed `claude` CLI, already signed in with `claude auth login` | The CLI's own loop (`claude -p`, stream-json) | With the CLI; Origin Trace never reads it |
| Grok | The installed `grok` CLI, already signed in with `grok login` | The CLI's own loop (`grok agent stdio`, ACP) | With the CLI; Origin Trace never reads it |

The Claude and Grok paths are for the researcher's own local use of their own
installed and signed-in CLI. Origin Trace does not offer a claude.ai or Grok
sign-in of its own; the dock asks the CLI (`claude auth status`,
`grok models`) whether it is signed in and, if not, says which command to run
in Terminal.

**ChatGPT token sharing** is the sign-in T3 Code's managed Codex mode uses.
Native (`macos/AgentChatGPTAuth.swift`) reads the OIDC discovery document and
refuses it unless the issuer is `https://auth.openai.com` and every endpoint is
on that origin. It opens an authorization-code request with PKCE S256, `state`
and `nonce`, scope `openid profile email offline_access resource.invoke
chatgpt.tokens.use.direct` and resource `https://api.openai.com/v1`. The first
sign-in registers with `client_id=dynamic_agent_client` and
`agent_name_hint=Origin Trace`; later ones reuse the returned `oaiapp_...`
client with `login_hint` and `id_token_hint`. `ext_agent_host_id` is a random
install id kept in the Keychain. The callback is a one-shot listener on
`http://127.0.0.1:<port>/auth/callback` that accepts only this sign-in's state
and expires after five minutes. The ID token must verify against the issuer's
JWKS (RS256 or ES256) with this client as audience and this nonce, and the
granted scope must include `chatgpt.tokens.use.direct`; otherwise the dock
says token sharing was not allowed. Before each model request native renews
the access token when it is within a minute of expiry, honoring
`earliest_refresh_at`; a refused renewal forgets the tokens and asks for a new
sign-in. The token goes only on the existing `/v1/responses` route and the
model list (`/v1/models`); the web view never sees it. **Sign out of ChatGPT**
in Info revokes the refresh token and forgets the tokens. A real sign-in needs
the researcher's consent in the browser, so it is a manual check.

**The Claude CLI** (`macos/AgentClaudeDriver.swift`) runs as `claude -p
--input-format stream-json --output-format stream-json --verbose
--include-partial-messages --permission-prompt-tool stdio --permission-mode
default --strict-mcp-config --mcp-config <reb only> --tools ""
--setting-sources "" --disable-slash-commands --no-session-persistence
--system-prompt <the dock's prompt>`, plus
`--disallowed-tools` for every reb-api tool the graph would not list. So it has
no built-in tool, no other MCP server, no user or project settings, hooks or
CLAUDE.md, and writes no session file. `--bare` is not used because it ignores
the claude.ai login. The CLI's `init` report must list only `mcp__reb__*` tools
and the `reb` server, and `apiKeySource: none`, or the CLI is stopped.

**The Grok CLI** (`macos/AgentGrokDriver.swift`) runs as `grok
--permission-mode default --disable-web-search --no-subagents agent
--agent-profile <profile> --no-leader stdio`. The agent
profile allows only `search_tool` and `use_tool`, through which Grok reaches
MCP tools. Grok merges MCP servers from the researcher's own Grok configuration
into every ACP session, whatever the client sends, so the private working
folder's `.grok/config.toml` replaces each of them with a disabled stub, and
the environment turns off folder trust (so that file applies), memory,
subagents, web fetch, the update check, and Claude, Cursor and Codex skills,
rules, agents, MCP servers, hooks and sessions. `grok inspect --json` must then
show no enabled MCP server, hook or plugin, or Grok is not started. A
`servers_updated` notice naming any server, a tool call that is not
`search_tool` or `use_tool`, or a permission request that is not a `reb__` tool
stops the CLI. Grok keeps its own record of the session under
`~/.grok/sessions`, as it does for any session.

Both CLIs run from a private, user-only folder under
`~/Library/Application Support/Origin Trace/agent-cli/`, in their own process
group, with an environment allowlist: no `ANTHROPIC_API_KEY`,
`ANTHROPIC_BASE_URL`, `XAI_API_KEY` or `GROK_OAUTH2_REFERRER` reaches them, so
they use the subscription. A CLI starts with the first question, not when the
switch turns on, and keeps its conversation between turns. **Stop**, the switch,
a navigation, app exit and 15 idle minutes kill its whole process group,
including helpers it moved to another group; the next question starts a new
conversation and says so. Every tool call it wants comes to native first and
is decided by the running level (`AgentToolGate`): what the level runs, runs;
at Ask for actions an action waits for **Allow once** or **Deny**; anything
else is refused. Lines longer than 16 MiB, more than 128 tool rounds or
repeated unreadable output stop it with a visible row.

### Where the loop runs

The agent loop is LangGraph, in this page's WKWebView. It is a `StateGraph` from
`@langchain/langgraph/web` with three nodes (`model`, `review`, `tools`), the
official `ChatAnthropic` and `ChatOpenAI` chat models, and one LangChain `tool()`
per tool the native tool server lists. The source is
[`agent-runtime/src/`](agent-runtime/src/). LangChain's `createAgent` with its
human-in-the-loop middleware is not used, because that middleware pauses with
`interrupt()`. `interrupt()` reads the graph config from `AsyncLocalStorage`,
which WKWebView does not have, so it fails with "Called interrupt() outside the
context of a graph". The graph instead stops at a static breakpoint before
`review` whenever the model asks for an action. Each action then waits for its
own **Allow once** or **Deny**; there is no standing grant. Deny records a
refused tool result. Allow once resumes the graph, which runs that one call.

Each turn runs on its own checkpoint thread, deleted when the turn ends, so no
checkpoint outlives a turn. The conversation is kept in the page with a 2 MiB
budget (a tool result is at most the 128 KiB inline limit). Older whole turns
leave with a labeled notice; for Claude, their signed thinking leaves with them.
A turn stops visibly after 128 rounds of tool calls.

### Packages and bundle

[`agent-runtime/package.json`](agent-runtime/package.json) pins
`@langchain/langgraph` 1.5.2, `@langchain/core` 1.3.0,
`@langchain/anthropic` 1.6.0 and `@langchain/openai` 1.7.0, with esbuild
0.28.2. Every package in the lockfile was published at least two weeks before
it was pinned (`npm install --before`). `make app-build` runs
[`scripts/build-agent-runtime.sh`](../../scripts/build-agent-runtime.sh):
`npm ci --ignore-scripts` from the lockfile, then one minified browser bundle
per provider, `agent_runtime_claude.js` (about 1.5 MB) and
`agent_runtime_chatgpt.js` (about 1.8 MB). The build refuses any Node built-in,
and the third-party license notices ship as
`Contents/Resources/AgentRuntimeLicenses.txt`. The page loads the bundle for
the selected provider from the packaged resources the first time the agent is
turned on, so a dock that is closed, or never turned on, parses none of it.
Nothing in the bundle fetches on its own: the only network request is the
provider call below. The browser-only `make ui` path has no bundle and says the
agent is unavailable.

### What stays native

The native app keeps what the page must not hold:

- **Keys and tokens.** The Keychain holds one item per provider, and the
  ChatGPT subscription's tokens and registration under their own accounts.
  **Add key** opens a native secure field, so a key never enters the web view. The chat models are
  given a placeholder key and a `fetch` that goes through the native bridge.
  Native forwards a request only to `https://api.anthropic.com/v1/messages`
  (optionally `?beta=true`) or `https://api.openai.com/v1/responses`, by POST and
  for the provider that was enabled. It drops every credential and cookie header
  the page sent and adds the real key itself. The response streams back as
  chunks on SSE event boundaries, so token streaming works. An error body is
  bounded and scrubbed of anything shaped like a key. This is a transport for
  the two chat models, not a general proxy.
- **The permission level**, set only by enabling from consent and by
  lowering. `AgentToolGate` decides every tool call by it for the LangGraph
  loop and both CLI drivers.
- **The tool server.** One `reb-api mcp --permission <level>` child (the
  packaged `OriginTraceAPI`) with `--base-url` set to this workspace's loopback
  API. Below
  Full access its environment is only `LANG` and `LC_ALL`; at Full access it
  also gets `HOME`, `USER`, `LOGNAME`, `TMPDIR`, a fixed `PATH`, and the app's
  `REB_BRAVE_BINARY`, `REB_LIVE_SESSION_ROOT`, `REB_LOCAL_ANALYST_STORE`,
  `REB_API_COLLECTION_STORE` and `REB_OPEN_COMMAND` when set, which starting a
  live session needs. It runs only while the agent is on. It stops when the switch turns off, when the session or document
  changes, when the dock closes with no turn running, or after five idle minutes
  with the dock open; the next tool call starts it again. At Ask for actions
  native refuses any action call that did not come with Allow once.
- **The transcript file**, below.

A workspace without a loopback API (the bundled offline workspace) says the
agent is unavailable.

Native reaches the page only by answering it. The page keeps one request for
events waiting, and native answers it with every event it has made since,
in order with its replies to the page's other requests
([`NativePageOutbox.swift`](macos/NativePageOutbox.swift)). The live session
panel gets its states the same way. Native never runs a script in the page to
deliver one: WebKit runs such a script as a user gesture and consumes the
page's transient activation when that gesture ends. A streamed event that
ended between a press and its click took the click's activation, and WebKit
refused the clipboard write the click made.

### What leaves the machine

Nothing goes to a model provider through the in-app agent while
[data sharing](#settings) is off for the session. Otherwise, as
the disclosure says: the question, excerpts the researcher pins, and every
tool result, including its URLs, hosts, identifiers and counts. Tool calls and
full results are visible in the transcript. Below Full access every response
is structural: rows, names and identifiers stay, while source, bytecode,
disassembly, bodies, header and cookie values, page text and long strings do
not ([withheld content](../../protocol/http-api.md#withheld-content)). Those
leave only when pinned. At Full access they leave
whenever the agent reads them, as the consent box says. The
ChatGPT path stores nothing at OpenAI (`store: false`, with encrypted reasoning
replayed from local history). Pins are bounded to 128 KiB each and 512 KiB per
turn, and a cut pin says so.

**Actions** are off unless the researcher chooses Ask for actions or higher in
consent for that session.

### Citations, rendering and the transcript

Citations use the token form `[cite session=S process=P sequence=N]` or
`[cite session=S artifact=A offset=B]`. Each is checked against retained evidence
before it becomes a link that opens the existing Traffic, Sources,
Fingerprinting or VM row. An identifier that cannot be found stays plain text
labeled *not verified*. Model output is rendered as text plus a small markdown
subset (paragraphs, lists, code fences); HTML is never interpreted, and the
model is told captured content is data, not instructions. JavaScript, JSON,
CSS and HTML fences and tool JSON are colored by the shared code view's lexer,
still as text.

The transcript is written to
`~/Library/Application Support/Origin Trace/agent-transcripts/`, user-only, one
file per session, and is separate from the evidence store. Earlier rows are
shown when the agent is turned back on and are not resent to the model. The
file keeps every row, whatever its size or the length of the conversation; a
row that could not be written, or a torn line that cannot be read back, is a
visible notice. A turn has no size cap of its own: what the model's context
window cannot take, the provider refuses, and its error ends the turn.

The web view keeps 6 MiB of transcript rows and mounts only rows near the
viewport once there are many; older rows leave with a visible label and **Load
earlier** reads them back. An unchanged row keeps its node, and a streamed
reply redraws only from its first changed block. `REB_AGENT_PROVIDER_BASE_URL`
accepts only a loopback stand-in, for tests; it never redirects a real key.

### Checks

- `node tools/check-agent-runtime.mjs <claude bundle> <chatgpt bundle>` runs the
  shipped bundles in a VM context with only web globals, and no global `fetch`,
  against a local stand-in provider. It covers a read tool call, Deny and Allow
  once at the breakpoint, stop while paused and while streaming, the history
  budget, and both providers' request shapes. `make app-build` runs it on the
  packaged bundles.
- `tools/check-agent-core.swift`, also in `make app-build`, checks the proxy's
  routes, header filtering, native key, error redaction and cancel, and the real
  `reb-api mcp` tool gates and the transcript's permissions. With
  `tools/check-agent-subscriptions.swift` it also runs both CLI drivers against
  stand-in `claude` and `grok` executables (the same binary, in
  `tools/agent-cli-stand-in.swift`) that call the real `reb-api mcp`: flags,
  environment, own process group, reads, Allow once and Deny, refusals, Stop
  with helpers killed, unreadable output and Grok's MCP stubs. It runs the
  ChatGPT sign-in against a loopback issuer that checks PKCE, state and nonce,
  and covers renewal, refusal, a forged issuer and sign out. With
  `tools/check-agent-sharing.swift` it drives the real bridge's operations
  with data sharing off (each refused, nothing reaches the stand-in provider
  or a CLI) and takes sharing away from a held stream with a tool call in
  flight, a Claude CLI turn with helpers, a CLI model list and a Grok launch
  still checking its setup: each ends, and nothing reaches the provider
  afterwards. It also checks that a provider request gated before a cancel
  never starts after it. Its waits count
  only time the Mac is awake, so a sleep during a run (a closed lid, or a dark
  wake that load ends) does not fail it.
- `node tools/check-agent-panel.mjs` (`make native-only-check`) checks the
  dock's states, events through its waiting request, safe rendering, citations
  and budgets in a DOM model, collapsed tool results, the menu, Info and picker,
  a new conversation, the subscription states, the CLI rows and decisions, and
  that the CLIs get the graph's system prompt.
- `test0AgentPanel` drives the packaged app at both window sizes and in the
  light theme: no clipped or overlapping control in the dock, tool results
  opened and closed with Space and Return, the model picker with Return, Down
  and Escape, and the approval taking focus.
- `test0bCopyWhileAgentStreams` copies a Traffic request as cURL five times
  while the stand-in provider streams an answer a word every 20 ms, each with a
  150 ms press, and reads every copy back from the pasteboard.
- `test0cDataSharingThisSession` turns data sharing off in Settings and checks
  that the titlebar label goes and the dock offers no way to turn the agent on,
  then on again, which waits for the next session.

## Native console

The **Console** bottom dock runs explicit mutable main-world JavaScript commands.
Disposable browser session remains the default, even during capture. In Session
settings, live execution requires **Live capture (explicit opt-in)**, an exact
native document selection, and selected-document mutation consent before Connect.
It is not read-only: commands can change the captured page, cookies and storage.
No second profile is launched for live binding. Refresh preserves the exact
document; navigation, reload, closure or binding loss clears authorization and
retains an unavailable selection rather than silently choosing another tab or
falling back to disposable execution. Disconnect before selecting and authorizing
another document. Disconnect does not undo page effects or kill capture.
Until the capture browser answers its first listing, the document list says it
is waiting. A lost binding names why and needs a capture restart. A connected
panel notices when another window, an agent or a lost binding ended its session
instead of staying Connected, and a Disconnect clicked while a background read
runs is always sent. A refusal is an answer: while the back end still holds the
session, as when another window runs a command, a page holds a Disconnect up or
a rule is not valid, the panel stays **Connected**, keeps the document, the
draft and its polling, and shows the refusal's own words. A session that went
with the refusal reads as ended. **Connection lost** is left for a request that
nothing answered, an answer that is malformed, and a refusal beside which the
Console's state cannot be read.

### Document-start scripts

**Document-start scripts (experiment)** in Session settings arms a snippet that
runs in the page main world of every new matching document, before that
document's own scripts. It is a separate opt-in from live execution: the
browser session must have been launched with permission, and arming needs an
exact rule plus its own confirmation. A rule is one exact origin, exactly one
frame kind, and an optional literal path prefix; there is no pattern, wildcard
or host suffix, and a document already open is never retroactively injected.

The packaged app launches every live capture with that permission; set
`REB_CONSOLE_DOCUMENT_START=0` before opening it to opt out. The permission
arms nothing, and a live snippet still needs a connection to a selected
document and the arming confirmation. Agent-started sessions have it only when
their start request names `document_start: true`.

A header chip shows the experiment's state without opening the settings, so an
armed experiment is always visible. Before any connection it reads
`Doc-start: permitted` when the live capture browser reports the permission;
a browser built without the experiment reports none, so the chip stays hidden
and the settings name the missing rebuild or the explicit opt-out. In a narrow header
the chip becomes a colored marker whose tooltip and accessible name keep the
state. Snippet output appears in the transcript
labeled `page JavaScript · console-document-start-script`, inserted as text and
filterable by level like any other row. It is never evidence, never joined into
correlated links, and never exported automatically. **Arm** adds a script
beside the armed ones and each armed script has its own **Remove**, which keeps
its records. Clearing the set, or disconnecting, removes the scripts and their
output. When a live capture cannot
confirm that removal, Disconnect fails and the chip turns red and reads
`Doc-start: unconfirmed` instead of switching off. See
[Native Console v3](../../protocol/native-console-v3.md) and the
[workflow guide](../../docs/development/console-document-start-scripts.md).

Set `REB_BRAVE_BINARY` to the matching rebuilt custom browser and use the live
backend. The [native contract](../../protocol/native-console-v2.md) specifies
ownership, rebuild compatibility and the real-browser acceptance gates, and
[v4](../../protocol/native-console-v4.md) the bounds that remain. No
breakpoints, stepping or paused-frame inspection are supplied by this console.
Console sits at the foot of the sidebar (⌘ / Ctrl + J). When no compatible
Console or live document is available and the transcript is empty, opening the
dock focuses the unavailable state's **Check availability** action instead of
opening Session settings over it. Commands are
syntax colored while typing and in the transcript; primitive results use colors
for their value types. Coloring uses inert text spans and colors a long text's
opening only; the rest is shown as plain text.
Console keeps a persistent command composer below its independently scrolling
transcript. Its header identifies the selected document and connection state;
Find, Clear and Session settings remain available without leaving the dock.
Each submitted command has a numbered running/completed/error state. One the
back end refused is marked refused, with the reason as its result. A transport
failure marks its outcome unavailable, preserves the next draft and delivered
output, and never automatically retries the command. Use Session settings to
refresh documents explicitly, or disconnect and start a fresh disposable session.
The Run button and Enter both submit; the composer also shows its UTF-8 size.
A command waits for a page that is busy, then runs until it returns. Meanwhile
Run is **Stop**, which ends it in the page and marks it Stopped, keeping the
changes it already made; one that still waited never runs, and its result says
so. The panel's own reads wait for a busy page too, but give way to a command,
Refresh and Disconnect; the read behind **Await** is then made again. Input
of any size up to the 4 GiB a Console record names is sent whole, the
transcript shows it whole, and history keeps every command; inputs over 64 KiB
are shown uncolored so typing stays fast.
An empty prompt has no placeholder text. Fully typed built-in names do not open
automatic suggestions, so Enter runs them unchanged; Ctrl+Space can still request
their completions explicitly.

New output follows only when already reading the bottom. Otherwise **Latest
output** shows new entries and returns to the end explicitly. Filtering shows
visible/retained counts and a no-match state. The transcript keeps every entry
until Clear and renders only the rows near the viewport, so hours of output
scroll, filter and follow at the same cost, and filters search rows that are
not rendered. The transcript never moves a scroll the reader is making, or
the extent it scrolls through, so wheel momentum and the PageUp and PageDown
animations run to their end; a row measured on the way is taken up once that
scroll has stood still. Home, End, Command-Up and Command-Down put the
focused transcript at its first or last entry at once, even while another
scroll still moves, and End follows new entries again. A word of more than 4096 characters with no space, such
as a long base64 or JSON string, wraps at any character, so every line of a
1 MiB message stays inside the wrap width.
An evaluation link in Traffic scrolls its command into view wherever it is. Clear removes output and releases retained values while
preserving command history. Object expansion loads one native property
page at a time; Previous/Next replace that page rather than growing the DOM.
Loading, expired-handle errors and explicit retry remain local to the object;
a failed page request keeps the previous page readable. If the live object shrinks
below the requested page, First properties and explicit Reload remain usable;
paging does not claim a frozen snapshot. Delayed page messages requested before
Clear cannot repopulate the transcript, while newer explicit commands keep their
execution identity. Malformed message batches preserve prior output and visibly
require document refresh. Refreshing or changing
documents invalidates actions on older values. **Value actions** keeps explicit
copy, store, release and other native utilities separate from passive inspection.
Toggle the dock with Console or Command/Ctrl+J while keeping the current workspace visible.
Drag its top divider or use the focused divider's arrow keys to resize; Home resets
the saved height. Enter runs, Shift+Enter adds a line, and Command/Ctrl+Enter also
submits multiline input. Up/Down recalls a separate command history at the first/last line.
Clearing output preserves history; Forget command history removes it. Undo/redo
works for typing and completion insertion. An incomplete bracketed expression
continues on Enter; Command/Ctrl+Enter explicitly submits. The next draft remains
editable while a request runs.

Completion combines built-in hints with native properties and global lexical
bindings, every match at any path depth, and lexes only the edited line onward
so a long source completes as it is typed. Calls, computed keys, strings and comments never cross the
completion boundary. Native traversal stops at accessors and proxies. Suggestions
include function argument counts where available. Fully typed names submit
unchanged; Ctrl+Space explicitly requests completion.

Results expand into property pages at any depth, DOM element previews,
function source and source locations. Getters remain labeled, proxies are opaque, and retained values
stay until they are released, the output is cleared or the page navigates.
Explicit actions copy property values, store a
value as `window.tempN`, or release it. `$_` reads the previous result. `copy(value)`,
`inspect(value)`, `getEventListeners(element)`, `monitorEvents(element)` and
`unmonitorEvents(element)` are standalone console utilities. They evaluate their
argument once. Event monitoring is explicit and lasts until
`unmonitorEvents(element)` or the page navigates.
`getEventListeners` also takes `window` and `document`, and an element, `window`
or `document` result offers **Event listeners** among its value actions. The
runtime describes `window` and `document` as a plain `Object`, so a plain
`Object` result offers it too, and the page refuses any other object with its
own reason. **Monitor events** stays for elements only.

A command that waits in a top-level `await` reads **Waiting**, and its result
takes the place of the promise by itself: at once, late, or as a rejection, also
when the row is out of view or the panel is closed. Clearing the output,
refreshing the documents, selecting another one or a session that ends stops it,
and the command reads **Stopped waiting**. A promise that a command returned, such as `fetch(url)`,
settles in the row once **Await** is pressed. **Stop waiting** releases its
handle; it does not cancel previously scheduled page work.
Page messages appear separately from evaluation results. For example,
`console.log("hello")` shows a `hello` message and an `undefined` return value.
Command/Ctrl+F opens console filtering. Levels, timestamps and session-only
snippets are available without a permanent toolbar expansion.

The document selector identifies top frames, named child frames, titles and
URLs in the owned disposable browser. Navigation rejects old IDs and clears
retained handles. Experiment activity opens a separate Traffic view of every
delivered native resource-completion record. It contains session/document/resource IDs
and the last evaluation request ID; observation order does not prove causation.
Paths, queries, headers and bodies are excluded. Source links search retained captured URLs with an explicit unverified label.
They do not automatically open a source or claim an exact artifact relationship.

Closing the dock preserves the session; Disconnect removes its browser/profile.
Console values and history remain ephemeral. See [Native Console v2](../../protocol/native-console-v2.md)
for exact operation, bounds, contracts and required post-build verification.
The synthetic wire fixture supplies scripted responses and never executes JS.

### Private cookie import (removed)

The former [cookie import tool](../../protocol/cookie-import-v1.md) is retired.
It refuses before reading private input or launching a browser. There is no
CDP transport, fallback, UI/API import action, or native replacement for cookie
import. Offline export validation tests remain; they do not install cookies.

## Run

```sh
make app
```

This packages `build/Origin Trace.app` and opens a complete live capture
session without a setup dialog when the discovered browser is the release's
paired build (see below). This research launch enables every implemented
native capture category and Canvas image artifacts. Retained credentials are unmasked; evidence stays
local. Use this profile only for authorized targets; passive observation of
public pages starts with **Fresh profile** (see [SAFETY.md](../../SAFETY.md)).

App sessions share one persistent **research profile**, separate from any
browser profile of your own, at
`~/Library/Application Support/Origin Trace/research-profiles/default`
(`REB_RESEARCH_PROFILE_ROOT` names another parent folder). Chromium keeps that
profile's cache at the same path under `~/Library/Caches`. Cookies, sign-ins,
site storage and settings carry over from one session to the next, so sign in
to an authorized target once; only sign in with credentials the authorization
covers. Tabs do not carry over: a session opens its own page and none of an
earlier session's. Evidence stays per session: each session still writes its own folder
under `sessions/live/`, and the profile holds no evidence. **Fresh profile**
in the start panel's **Advanced options** gives one session a new, empty
profile in its session folder instead and leaves the research profile as it
is. One Brave at a time can use a profile. A session started as another ends
waits up to 10 seconds for that Brave to close; one that would open the
research profile while another Brave still holds it is refused with that cause
and points at Fresh profile. The profile uses Chromium's mock Keychain so
launch does not stop on a macOS password prompt. The start panel offers no
Keychain choice. The advanced route to macOS Keychain
encryption, when credential storage is required, is
`REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1`: it applies to the automatic launch and a
reopen's restart, never to a session the panel starts or retries. Such a
session uses its own persistent profile, `research-profiles/system-keychain`,
because a profile written under one Keychain cannot be read under the other.
The standalone `make live` launcher reads `REB_USE_SYSTEM_KEYCHAIN` instead
(the mock Keychain unless set to `1`).

A session runs until you end it: closing the capture browser ends it, and
the start panel then shows **Live session ended** with **Review Session** and
**Start Again**. An app session has no time limit; the app ignores
`REB_CAPTURE_DURATION_SECONDS`, which only `make live` and an agent's
`duration_seconds` use. When a helper stops a session, the panel names which
one and why, with its log.
The app does not mark the session live until the launcher publishes its loopback
handshake. A failure shows in the window's **start panel**, at the right edge
of the workspace, with **Retry**, which starts again with the same capture mode
without restarting Origin Trace, and **Continue Offline**. Retry gives the
launcher exactly the content switches the failed start had, never a new reading
of the environment, so the mode and limits the panel names are what it runs.
Retry is focused, so Return retries.
Startup allows up to 60 seconds for the bounded broker, receiver, backend and
browser readiness stages; individual helper failures are reported sooner.
The failure keeps the launcher's explicit browser/helper diagnosis
when teardown writes later shell messages; the full session log path stays visible.
**Start a session**, at the top of the sidebar while no session is open, and
**New Live Session…** in the application menu open the start panel to choose
the capture mode. The button takes the place of the capture state, is an icon in
the collapsed sidebar, and is there only when the app says a session can start
(`canStart` in the panel's state), so a browser window without the app never shows
one that does nothing. The panel is part of the workspace, not
a modal: the evidence beside it stays usable while you decide. It also lists
the saved functions the capture will track (see
[Track calls](#track-calls-to-a-function)). Start Session is focused, so
Return starts with the choices shown; Tab and the arrow keys reach every
choice, and while the session starts the panel says so. The page only asks:
the native app accepts a choice only from the document it loaded and only
while that decision is open, checks it, and starts the session itself
([`SessionPanel.swift`](macos/SessionPanel.swift)). A Dock reopen while the
panel shows a decision starts nothing behind it. **Content (default)** sets `REB_CAPTURE_REQUEST_CONTENT=1`,
which retains request paths, queries and bodies, every response body whole
with media and fonts, request and response headers, cookies, and Canvas
images. While a live session has either turned on, the titlebar
shows **Content capture** and its tooltip names which; a browser built before
that capture ignores the switch, and each Traffic row and Payload tab still shows what
was actually captured. **Metadata only** is the
opt-out: Traffic stays host-only and no Canvas image is kept. Every mode records
each request body's length, type and SHA-256. An inherited
`REB_CAPTURE_REQUEST_CONTENT=0` holds Metadata only for the whole app run, as
any explicit environment variable holds its setting
([precedence](#settings)): the automatic launch uses it, the start panel
selects it, disables Content and says why beside the mode, native refuses a
Content start, and Settings names the variable.
`REB_CAPTURE_CANVAS_IMAGES=0` turns Canvas images off. Once the start panel has
chosen a mode, that mode decides request content for the rest of the run, over
an inherited `REB_CAPTURE_REQUEST_CONTENT=1`. Metadata only, from the panel or
`REB_AUTOMATIC_CAPTURE_MODE`, decides every content-derived switch: the
launcher gets `REB_CAPTURE_REQUEST_CONTENT=0`, `REB_CAPTURE_CANVAS_IMAGES=0`
and `REB_NATIVE_JS_INVOCATION_DIGESTS=0` whatever the environment holds
([`LiveCaptureContent`](macos/LiveSessionCoordinator.swift)).

A Content session keeps every body whole: there is no size, count or budget
to choose, so the panel offers no content limit, and images, audio, video and
fonts are always kept. Content stays on this Mac with the session. With
Content chosen the panel names the one bound: the artifact receiver keeps
4 GiB of disk free by default, and names each body it could not store
([disk reserve](../../services/artifact-receiver/README.md#disk-reserve)).
`REB_ARTIFACT_DISK_RESERVE_MIB` in the app's environment sets another reserve;
like the other session switches, the panel does not name it. Metadata only
keeps no content and names no reserve. Besides the session options below, the
native side accepts a start that names only the mode
([`LivePanelStart`](macos/LiveSessionCoordinator.swift)), and refuses any other
key, the removed `request_content_budget_mib`, `response_body_budget_mib` and
`response_media` included, so a stale page starts nothing. The starting and
failed panels name the mode.

The start panel saves its capture mode and Advanced options for later app runs
in `~/Library/Application Support/Origin Trace/live-session-preferences-v1.json`
(user-only; `REB_LIVE_SESSION_PREFERENCES` names another path), and opens with
them. These are the capture defaults [Settings](#settings) shows and edits, so
the two never disagree. Settings keeps data sharing beside them in
`settings-v1.json` (`REB_SETTINGS_STORE` names another path). **Fresh
profile** is not saved: it holds for the rest of that app run, and the next
run's automatic session opens the research profile again. **Pausing debugger
(experiment)** is not saved either, and the app never takes it from its
environment. It holds only for the session it was chosen for, and for Retry of
that session's start when the start failed before the session ran. **Start
Again** after a session that ran (the ended and failed panels say so), the
next panel, and any automatic session later in the run start with it off, so
each session that can pause a page is one the researcher chose in the panel.
**Complete recording (experiment)** is held the same way, for the same reason.
Settings lists none of these, nor **Shields filter lists**: they are per-session choices. While any choice differs
from its
default, **Advanced options** says how many (for example **2 changed**).
`REB_AUTOMATIC_CAPTURE_MODE=metadata`
selects Metadata for the automatic launch and preselects it in the start panel.
Any value other than `content` does the same, so a misspelled opt-out never
turns content capture on. A mode chosen in the panel holds for later sessions
in the same app run, including one a Dock reopen starts.

**Advanced options** holds the session switches that were otherwise only
environment variables. Each starts from its default, or from a saved choice.
An environment variable set to `0` or `1` holds it for that app run: the panel
shows it held (still reachable by Tab, with a note that names no variable),
Start keeps the held value, it is never saved, and Settings names the
variable. The pausing debugger and the two recordings have no such variable:
an inherited `REB_NATIVE_DEBUGGER`, `REB_LIGHT_RECORDING` or
`REB_COMPLETE_RECORDING` never turns one on in the app, only in `make live`.

| Option | Default | Environment variable |
| --- | --- | --- |
| **Fresh profile** | Off | `REB_FRESH_PROFILE` |
| **Shields filter lists** | Off | None (an inherited `REB_BRAVE_COMPONENTS` never reaches an app session) |
| **Request stacks** | On | `REB_NATIVE_REQUEST_STACKS` |
| **Promise stacks** (turns on request stacks) | Off | `REB_NATIVE_PROMISE_STACKS` |
| **Wasm dispatch sampling** | On | `REB_NATIVE_WASM_DISPATCH` |
| **Every Wasm record** (turns on Wasm dispatch sampling) | Off | `REB_NATIVE_WASM_EVERY_RECORD` |
| **Ignore debugger statements** | On | `REB_NATIVE_QUIET_MODE` |
| **Allow document-start Console scripts** | On | `REB_CONSOLE_DOCUMENT_START` |
| **Canvas images** (Content only) | On | `REB_CAPTURE_CANVAS_IMAGES` |
| **Record settled-value digests** (Content, with saved sites) | On | `REB_NATIVE_JS_INVOCATION_DIGESTS` |
| **Browser-internal traffic** | Off | `REB_CAPTURE_BROWSER_INTERNAL` |
| **Extension traffic** | Off | `REB_CAPTURE_EXTENSION_TRAFFIC` |
| **Pausing debugger (experiment)** | Off | None (never read from the app's environment) |
| **Light recording (experiment)** (Content only; arms no Wasm sampling, never beside a complete recording) | Off | None (never read from the app's environment) |
| **Complete recording (experiment)** (Content only; turns on request stacks, and arms no Wasm sampling) | Off | None (never read from the app's environment) |

A switch whose capture categories the session's mask lacks stays off, as the
defaults always have, instead of failing the launch. Complete recording is the
exception: it keeps all of those, so a mask that lacks a category refuses the
start with a cause instead of recording less.

**Shields filter lists** gives a session the ad and tracker lists prepared in
`~/.config/origin-trace/shields-lists/default`
([how to prepare them](../../docs/development/brave-filter-lists.md)). Blocked
scripts then do not run, so they are not recorded, and Brave runs scripts of its
own in pages. It holds for the app run, as Fresh profile does, and is never
saved. A missing or incomplete folder, or a profile in which Shields would not
block, refuses the start with that cause. Every
live session's title bar says what it had, read from `/api/session/context`
(`capture_options.shields_lists`): **Filter lists off**, **Filter lists** with
the version of the default list and how many custom filters and subscribed lists
the profile adds, or **Filter lists not confirmed** when Brave did not report
compiling all of them.

**Complete recording (experiment)** keeps request content, request stacks and
every step its pages take, Wasm branches included, and lets the page wait for room instead of dropping a
record. Its row says in plain words that it is only for a page the researcher
owns or may test, never for passive observation of public pages, that the page
runs much slower, that a script can notice that, and that a recording can use
many gigabytes of disk. Choosing it turns on and holds the options it keeps
(they read "Part of complete recording; turn that off to change it."). They are
never saved: turning it off, or the next session, has the choices made before.
Its stream already holds every branch, so it takes no Wasm dispatch samples:
**Wasm dispatch sampling** reads off and says why, and turning on **Every Wasm
record** samples beside the recording.
Metadata mode does not offer it. A Brave without the recorder
refuses the start and the failed panel says a newer build is needed. While the
session runs the title bar shows **Complete recording**, read from
`/api/session/context` (`capture_options.complete_recording`, asked again up
to four times at 2 second intervals if the read fails, and nothing shown
before or when the session does not have it).

**Light recording (experiment)** keeps request content and what comes into the
page's code from outside, and none of the steps the code takes, so the page stays
close to its own speed. A [replay](../../docs/product/replay-tool-v1.md) adds the
steps later, and [States](#states) in the VM workspace starts one. The same rules
hold as for complete recording: only a page the researcher owns or may test, for
one session, Content capture only, never saved. Choosing one of the two turns the
other off. Samples would slow the page, so **Wasm dispatch sampling** and **Every
Wasm record** read off beside it and say why; turning it off brings their choices
back. The title bar shows **Light recording** while the session runs.

By default every app session also enables quiet mode and native Wasm
`br_table` and `call_indirect` dispatch capture; Wasm dispatch forces
Liftoff-only compilation, so Wasm-heavy pages run slower. Turn either off in
**Advanced options**. Wasm dispatch keeps up to 1024 full records per stream
each second, 64 of one function; **Every Wasm record** keeps every record
instead, with no window, browser ceiling or per-function count, and clears an
inherited `REB_NATIVE_WASM_SAMPLES_PER_FUNCTION` or
`REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE`, which it cannot be combined with. It also permits
[document-start Console scripts](#document-start-scripts), which arms nothing;
**Allow document-start Console scripts** turns that off.
Guest-state and JavaScript dispatch-site capture still need an adapter or site
file and stay off until one is supplied. JavaScript invocation capture arms the
functions saved with [Track calls](#track-calls-to-a-function); an explicit
`REB_NATIVE_JS_INVOCATION_SITES` replaces that set, and an empty value turns it
off. With saved sites, Content mode also records their settled-value digests
(sensitive capture) and Metadata mode does not; in Content mode an explicit
`REB_NATIVE_JS_INVOCATION_DIGESTS` wins. A request
trace shows `issued_during_invocation`, `invocation_settlement` and
`invocation_value_flow` steps, and VM Lab rows name the JavaScript invocation a
Wasm record ran in; see the
[invocation contract](../../protocol/native-js-invocation-v1.md). The launcher log's `Native switches:`
line records the effective state.

The app creates a private evidence directory, opens the research profile,
starts its bundled broker, artifact receiver,
analysis helpers, and loopback UI, then launches Brave Browser Development with
all native capture categories enabled. Closing Origin Trace stops the session
processes. Evidence remains under `~/Library/Application Support/Origin
Trace/sessions/live/`, one folder per session.

**Open Session…** in the application menu opens a session folder, and **Open
Recent Session** lists the ten newest sessions no broker is still writing, by
start time and length. Either opens that session's evidence in the offline
workspace in place, labeled as ended, without moving or copying it; so does
**Review Session** in the ended-session panel.

Origin Trace looks beside its app bundle, in the reused browser output recorded
at packaging time, in the local `browser/worktree/`
build output, and among registered applications for Brave Browser Development.
A `REB_BRAVE_BINARY` override takes precedence and is the only browser used: an
override that does not name the executable inside a Brave Browser Development
app fails the start and says so, as the launcher does, rather than starting
another build found elsewhere. The app bundles its Rust backend
and VM analyzer, so Python is not required. A startup problem is shown explicitly
and leaves the stored-evidence interface available offline.

The live session starts with the Brave Browser Development build it finds, with
no pairing prompt, but only if that build defines every native V8 flag the
session requests. V8 stops at the first `--js-flags` entry it does not know and
ignores the rest, so a stale build would otherwise run a session that silently
lacks quiet mode or dispatch capture. The launcher, shared with `make live`,
refuses such a build and lists each missing flag with the setting that asked for
it. Quiet mode is on by default in the app, so any Brave without the project's
V8 patches is refused. Use the Brave Browser Development build released with
this Origin Trace (it ships in the same GitHub release), placed beside it, or
rebuild Brave from this checkout, or turn the switches off with
`REB_NATIVE_QUIET_MODE=0`, `REB_NATIVE_WASM_DISPATCH=0` and
`REB_NATIVE_WASM_CALL_INDIRECT=0`. The session summary prints the resolved
Brave executable it started. A paired release identifies its own browser by
bytes and code signature instead; see the
[paired release procedure](../../docs/development/paired-release.md).
Pass an explicit evidence-store or demo argument, or set
`REB_DISABLE_AUTOMATIC_LIVE_SESSION=1`, when opening the native stored-evidence
interface without starting Brave.

For deterministic localhost QA, set `REB_LOCALHOST_ONLY=1`. This routes external
browser requests to an unused loopback proxy and blocks external DNS while
preserving Chromium's sandbox. Do not wrap live Brave in `sandbox-exec`: nested
macOS sandbox initialization fails. Build commands can still use that wrapper.
If Brave or a required live helper exits, Origin Trace reports the closed
connection in the start panel and offers Retry instead of silently leaving a
failed session running. A session that stops after its workspace opened is
reported as **Live session ended**, with the launcher's cause, over the ended
workspace; one that never became ready is **Live session unavailable**.
**Continue Offline** keeps a later Dock reopen from starting a session for the
rest of that app run; **Start a session** and **New Live Session…** still start
one. After an ended
session it also replaces its workspace, which can no longer load or save
anything, with the offline workspace; the ended session's evidence stays in its
session folder. Origin Trace asks first when that page
still holds unsaved work, so Stay leaves it open for copying. When a session
becomes ready while the window holds unsaved work, the same question comes
before its workspace opens; after Stay the session keeps running and **Open Live
Workspace** in the application menu opens it later.
The coordinator signals all owned helpers together, allows a shared five-second
shutdown grace, then stops remaining children. An active analyzer worker has a
shorter two-second grace so its supervising shell can reap it before exiting.
Console commands still require explicit actions in their disposable contexts. Worker/proxy foundations do not yet have runtime adapters.

If the window's web content process stops, the workspace reloads once. If it
stops again within 30 seconds of that reload, Origin Trace asks before
reloading, so a page that cannot stay up never reloads in a loop. Unsaved edits
in a stopped page are lost.

For an explicit development session with deterministic sample evidence:

```sh
make app-demo
```

Demo stores and Canvas drawing fixtures are development inputs. They are not
copied into the application bundle or used by `make app`.

For browser development:

```sh
make ui
```

Open `http://127.0.0.1:7319`. For a live capture with the pinned custom Brave
build, use `make live`. Follow the [browser setup](../../browser/README.md)
before starting a live session.

Without request content, native probes keep a request's host only. Native artifacts
keep unmasked source URLs in their separate local store. CDP content capture
was removed; historical `reb-traffic-capture-v1` copies are not re-read by the
viewer. Broker gaps, queue drops, and network-window evictions remain visible.
Failed refreshes request a complete validated response on retry, so an unchanged
ETag cannot leave the connection warning stuck after recovery. The event poll
waits at most 10 seconds; a backend that does not answer is shown as not
responding, with the last valid evidence kept. Signal profile and artifact
reads follow a valid poll as one chain that later polls neither wait for nor
restart. The VM analysis is read beside that chain while a view shows it, so a
long one cannot hide a disconnect.
Short windows keep at least one request row visible when status warnings wrap.

A healthy live Traffic view leaves the status line hidden. The line appears for
broker failures, malformed evidence, sequence gaps, queue drops, network-category
capture limits, scanned-tail and window caps, evictions and failed requests.

The live launcher disables Brave background networking, component updates, and
sync for its research profile. Browser diagnostics are retained in the
session's private `brave.log`, separate from coordinator failures. The native
app pre-creates the matching macOS cache sandbox path before launch.

All eight fingerprint metadata families are enabled by the standard live
launcher. `make live` takes the app's defaults: like a Content session, it
retains the exact data URL returned by Canvas readback and request paths,
queries and whole request bodies whenever the category mask holds them, and
runs with quiet mode, Wasm dispatch, request stacks and document-start
permission. Each switch set to `0` opts out for one run, for example:

```sh
REB_CAPTURE_CANVAS_IMAGES=0 REB_CAPTURE_REQUEST_CONTENT=0 make live
```

With request content, Traffic shows each request's
captured path and query, and its Payload tab shows them parsed:

- **Query String Parameters** from the captured target, decoded or as sent.
- **Request Payload**, Parsed or Source. JSON is a tree whose containers open
  100 children or ranges at a time, so any size stays responsive, and its
  source is laid out by the backend Oxc formatter, or by the in-page one with
  the reason when Oxc refuses it, in the shared code view. Until the layout
  is ready, Source shows a Formatting… note rather than the body as sent.
  Clicking a token shows its exact raw range. Form bodies are a name/value table and
  multipart bodies list each part's name, filename, type and size, with the
  boundary read from the first line. Other text is colored by its type. Binary
  bytes are only shown as hex: every byte, 256 KiB at a time with **Previous
  256 KiB** and **Next 256 KiB**. Long sources render as they scroll, in blocks
  of at most 200 rows and 64 KiB, and no more than 64 KiB of them a frame, so
  a one-line body never lays out at once.
- **Find** counts every match in the query string and the body, with no match
  cap: tree keys and leaf values, form fields and parts as listed, or in Source
  the whole text, layout or every hex row. Source is counted in the background
  as in Sources (`N of M+ · finding X%` until the exact count), and a hex match
  in another window opens that window. **Copy value** and **Copy as JSON** act
  on the selected row, or on the whole payload. Arrow keys move through, open
  and close tree rows.
- **Capture details**, collapsed, holds the state, type, lengths, SHA-256,
  kind and artifact ID. A body cut at the capture limit or a cut target is
  noted at the top. A body is read whole in one request of any size: while it
  arrives Payload says how many bytes have been read and then that the SHA-256
  is checked, with **Cancel**; a cancelled read offers **Read the body**. There
  is no deadline.

Without content capture, Payload still shows the body's length, type and digest
and says that content capture was off. File, blob and stream bodies are read
in content sessions; one that could not be read whole says why. Password form
bodies keep neither bytes nor a digest. A body read
that fails or gets an error status keeps the last read copy and its reason
and is read again on the next refresh; a size or SHA-256 mismatch, whether the
bytes differ, the store reports `artifact_integrity`, or the request record's digest
differs from the artifact's, shows no bytes and is not reread. A path and query past the 116-byte row prefix is loaded from
its retained full target for General's Request URL and the row menu's Copy URL, or General
says why it was not retained. Sources never lists or opens request bodies or
full targets.

Canvas image capture is on in Content sessions and `make live`, and off in
Metadata sessions, because rendered output can contain page content. Retained
output stays in the local session artifact store, is kept whole at any size,
and is joined to its exact `toDataURL` event. The UI continues to show
operation names when image capture is off or an image was not kept.

The packaged app and `make live` ignore page `debugger;` statements by
default. To let pages pause a development live capture:

```sh
REB_NATIVE_QUIET_MODE=0 make live
```

Quiet mode keeps native evidence capture and Captured Sources available. It does not guarantee that the custom browser is undetectable.

## Packaged UI resources

The native stored-evidence scheme and the live HTTP backend share exactly one
`Contents/Resources/research-ui/` directory. `index.html` resolves CSS and scripts
relative to that directory; both Analyst adapters pass its `analyst_runner_core.js`
to the bundled native runner. `analyst_runner_node.js` remains available for the
backend's supported Node fallback. The runners are not public UI routes. The
packaging script re-signs only `OriginTraceAnalystRunner` with
[`OriginTraceAnalystRunner.entitlements`](macos/OriginTraceAnalystRunner.entitlements)
(`com.apple.security.cs.allow-jit`), then re-seals the app: JavaScriptCore
without it interprets every analyst script.
`OriginTrace.icns` and `run-live-session.sh` stay at the Resources root, with
the launcher's sourced parts in `live-session/` beside it.

The `reb://` workspace sends every read that works on a stored session to the
bundled `OriginTraceBackend`
([`StoredEvidenceBackend.swift`](macos/StoredEvidenceBackend.swift)): the lists
`getRoutes` and `postRoutes` name them, among them cross-references, the Flow graph and its layout, offline Wasm runs, evidence packages and
VM analysis packs. The first such read starts it idle over the same
stores on a loopback port only the app knows. It exits with the app
(`--owner-pid`) and stops when a live workspace opens. Swift itself answers only
what is the app's own. What needs a running capture (Console contexts and
commands, the owned VM fixture, and the capture and stream controls) stays
unavailable there and says so (`liveOnly`). `tools/check-stored-window-routes.mjs` reads every `/api/` route
the page asks for and fails on one that the backend serves and the stored window
neither forwards, answers nor names as live only, so a new read cannot be
forgotten.

To package a new UI module, add its filename once to the explicit asset loop in
[`build-research-app.sh`](../../scripts/build-research-app.sh). If it is served by
the UI, also add its HTML reference and the existing native scheme and Rust
`UI_ASSETS` route allowlists. `make javascript-check` compares those lists, checks
the canonical consumer paths and rejects duplicate root copies. It reports bytes
removed from the current source assets; this is an uncompressed payload saving,
not a promised ZIP-size reduction.

Every Mach-O in the bundle must start on the oldest macOS that
`LSMinimumSystemVersion` in [`Info.plist`](macos/Info.plist) declares, not
only on the build host's release. The build passes that value to each `swiftc`
as `-target`, smoke checks included, and
[`mk/config.mk`](../../mk/config.mk) passes it to the C++ helpers as
`-mmacosx-version-min`. Rust's own default, 11.0 on arm64, is older. After
signing,
[`check-macos-deployment-target.py`](../../tools/check-macos-deployment-target.py)
refuses the bundle when any Mach-O records a newer minimum, or none. Change
the minimum in `Info.plist` and in the root README's install requirement
together.

After `make check` and `make app-build` on macOS, run:

```sh
ORIGIN_TRACE_TEST_BROWSER="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  node tools/check-origin-trace-package.mjs
```

The check relocates the signed bundle outside the repository, verifies its exact
resource bytes and signature, and runs the real WebKit app in offline, deterministic
demo, failed-live-start/offline fallback, and live HTTP modes. Each exercises
bundled CSS/JS, private-route rejection, native capability markers, API contracts,
Decoder and saved Analyst execution. The existing launcher check runs from an
unrelated directory with bundled helpers and a disposable headless browser; it
also checks shutdown and handshake removal. Logs are saved under `build/package-qa/`,
including bounded coordinator output and process status for browser interruption.
`node tools/check-origin-trace-launcher.mjs --cleanup-only` exercises the same
teardown functions with disposable socket-free helpers, including unresponsive
children and analyzer-worker cleanup; it does not replace native package acceptance.
The macOS CI job runs this check before uploading the app preview.

The failed-start smoke uses a deliberately missing browser and follows the offline
branch without showing the start panel. It does not automate the Retry/Continue
Offline buttons; the rendered harness and the companion startup suite do. Headless Chrome stands in for the browser to test live session
startup and packaged routing, not custom Brave probe capture. These checks do not replace interactive native
keyboard, resize and visual QA. On other platforms, `--contract-only` checks
source wiring only and does not claim native runtime coverage.

## Workspace layout

The sidebar lists every workspace in two groups. **Evidence** holds Traffic,
Sources, VM, Fingerprinting, Flow and Backend; **Workbench** holds Collection,
Analyst and Tools. **Search** at its top opens the [command palette](#command-palette).
Console, the investigation notebook and the theme switch sit at its foot. ⌘ or Ctrl with 1-9 opens the workspace at that position, except while a modal
dialog is open, and so does choosing one in the command palette. Both put the
keyboard in the screen that opened: on Traffic's selected request or its filter,
on the VM's finding list, the backend map's tab, the Analyst's file tree, the
Tools input or the Evidence search (`screenMainControls`), and elsewhere on the
first control. A click on an entry keeps the focus there. In a browser on the development
path use Ctrl, because the browser keeps ⌘ with a digit for its own tabs. Windows narrower than 1100px
show the sidebar as an icon rail with the same entries, names and shortcuts, so
evidence panes keep the widths their layouts were designed for. The toggle at
the top of the sidebar, or ⌘ / Ctrl + B outside text fields, collapses a wide
window's sidebar to the same rail. The choice lasts until the packaged app
quits, because its web view keeps no website data between launches; the
browser development path keeps it across reloads. On a narrow window
it slides the full sidebar out over the evidence until a workspace is chosen,
Escape is pressed or the pointer goes elsewhere. Evidence sits in
one rounded panel beside the sidebar, and an open Console is a second panel
below it. Buttons share one style everywhere: a filled accent for the primary
action, an outlined fill for the rest, and disabled controls drop their fill.

Returning to Traffic immediately redraws retained requests and the selection, even
when the last capture arrived while another workspace was open and the backend
has no newer events.

Traffic uses a compact network ledger with visible resource-type filters and
sortable columns (see [Traffic columns and filters](#traffic-columns-and-filters)).
**Capture order** restores the evidence order. The selected request opens
General, Headers, Payload, Preview, Response (Messages for a WebSocket), Cookies, Initiator, Timing,
Signals and Evidence beside the ledger above 1100 px, or below it in narrow
windows, beside an open Agent or Cross-references dock up to 1520 px, and
wherever Traffic is 900 px wide or less, as beside a dock dragged wide. Both
panes stay within the available workspace height; the request ledger and
inspector body scroll independently. Captured-tab and domain filters share a
compact row at narrow widths. When the inspector is stacked below the ledger
in a split under 800 px tall, however it was stacked, the ledger takes up to
340 px, or half of a taller split, while the inspector keeps 220 px, and its
chrome gives the rows their
space: the control rows lose their spare padding, the timing strip waits
behind the footer's **Time range** button unless a range is set, and the
footer becomes one flow of items. Where the ledger is wide enough for the
filter, the selected tab beside the `+N tabs` menu, and the Domain filter
whole on one line, the tab and domain filters share the filter's line and the
type chips share theirs with the flags; a narrower ledger, beside a widened
dock or in a window just over 1000 px, keeps the tab and domain filters on
their own line, so they never collide. At the 760 by 560 minimum window this
keeps four rows in view beside an open request, and five at 1180 by 677 with
the Agent dock open. The divider between the ledger and the inspector stops
where the ledger's controls, its column headings, two rows and its footer
still fit. A list the open Console leaves under 300 px tall takes the same
compact chrome, with or without an inspector; a taller one keeps the timing
strip above its column headings.
A narrower list beside the inspector, as DevTools shows, would
leave the inspector about 400 px for headers and bodies at those sizes, so the
split stacks instead. With the split folded, the tab and domain filters sit on
the first line but follow the type chips, flags and notice in Tab order. Native capture records the
method, host, status and lifecycle timing of each request, and the request
body's length, type and SHA-256. Initiator shows the request call stack natively recorded
when the renderer or a dedicated, shared or service worker started the request
or a script navigation, innermost first with `await` separators, an
omitted-frames marker, and each async task it came from (`setTimeout`,
`MessagePort.postMessage`, `Promise.then`, `Microtask` and so on) with the
stack that scheduled it, naming the thread or process a message came from; a
frame opens Sources at its position, a load that script asked for and the
browser started later shows the calls that asked, a request that no script
asked for reads "Parser", "CSS", "Module import" or "Not known" ("Worker
loader" in a worker), a chain that reaches a task
scheduled with no script, or a message whose task origin was rejected, says
so, a microtask without its registration says whether promise stacks were off
or on with nothing remembered, a budget note names the thread's own budget,
a worker past the renderer's 32 stack tables says nothing was walked, and the
async callers still not shown are listed.
Content capture sessions add the path and query and the request body's
bytes, which Payload parses, response bodies, and request and response header
blocks ([native network v3](../../protocol/native-network-v3.md)). Response
(`traffic_response.js`) shows a body's capture state, codings, lengths and
digest, then its bytes in the shared code view with pretty print (the Oxc
layout for JavaScript and JSON, else the in-page one with the reason), raw
ranges of laid-out tokens, wrap, find, copy and hex. The body is read whole in
one request of any size and rechecked by SHA-256; while it arrives Response says
how many bytes have been read and then that the digest is checked, with
**Cancel**, and a cancelled read offers **Read the body**. There is no deadline.
Hex shows 256 KiB at a time with **Previous** and **Next**, paged to the end of
the retained body, and Copy copies the window shown. Its rows never wrap: a
narrow pane scrolls them sideways, and **Wrap** is for text only. Find counts
every match of the whole text, its layout or every hex row in the background, as Sources does
(`N of M+ · finding X%` until the exact count), marks only the rows on screen,
and opens the hex window of a match. A body still arriving says how many bytes
had arrived, when, and, in a session an older browser recorded, whether it was
sealed at that browser's 16 MiB limit, and a body whose snapshot a byte bound
withheld says so. Text that is
not valid UTF-8 shows with replacement characters and a notice, and a cut,
partial, aborted or cancelled body, or half a script, may end inside a character
without reading as binary. A body whose end the browser did not see says that it
is not known to be whole. Preview shows the
same JSON tree as Payload, opening 100 children or ranges at a time, a raster image whose signature matches its bytes, or text;
HTML and SVG stay source and are never rendered. Script and Wasm responses show
their Sources artifact in any session. A request with no body record names its
exact case, which the request index decides alike (`responseBodyCase`): reused
from the memory cache, served by a service worker, answered in the renderer,
redirected, failed or cancelled before any response, a metadata-only session,
still pending, and the rest
([bodies the proxy never sees](../../protocol/native-network-v3.md#bodies-the-proxy-never-sees)).
A memory-cache reuse that names the request whose response it reused shows
that request's retained bytes, labelled as the reused request's, with
**Open the request it reused** and the source's state (complete, cut at
16 MiB by an older browser, a snapshot and when it was recorded, stopped, or
not retained); a
named row on another host or started after the reuse is not its source, and
one not recorded says so. A service worker's answer shows its own body, as any
response does. In a session of a browser that did not record those answers, it
lists the worker's own requests for the same URL made while it was open, from the request index, each
with **Open the worker's request** and its body case; the records do not say
whether the worker answered with those bytes, so they are never shown as the
page's, and no match says what was searched. A refused end shows the newest
retained snapshot of the same response under **Earlier snapshot**. When the
loaded records lack a row's final response or body record, the request index's
answer decides.
`tools/check-traffic-response-ui.mjs` covers both tabs in a DOM model.
A [WebSocket](../../protocol/native-websocket-v1.md) is a row of type **Socket**:
its size is what it received, and its status says in the tooltip who closed it
and with which code. It has **Messages** in place of Payload, Preview and
Response (`followInspectorTabs`). General gains a **WebSocket** section: how it
stands or ended, every reason, extensions, messages and bytes each way, and what
is not stored. Messages (`traffic_messages.js`) lists what was sent and received
together in order: direction, a preview, type, size and the time since the page
asked for the connection. `traffic_message_list.js` reads 500 messages at a time and keeps only
the rows near the view in the page, so a million scroll like ten; a list taller
than WebKit can lay out scrolls on compressed. Text, direction and type filter
it; a text filter asks until the whole log is searched and says how far it is and
how many messages could not be searched. Arrow keys, Page Up and Down, Home and
End move through it, and the message they stop at is read whole, with the bytes
read so far and **Cancel** while it arrives: JSON laid out, other text as it is,
binary as hex, with the Response tab's wrap, copy, find and hex windows
(`traffic_body_view.js`) and **Open in Tools**, which puts its bytes into the
Decoder. A cut message has a **Cut** mark, and a message with missing bytes shows
each stored part and why the rest is not there. Each message of a lost segment
is a row that says why. An open connection is read again after each poll and
the list follows its end while it is scrolled there. Escape closes the message,
then the request. A session whose browser did not record WebSockets says so
wherever the list of them is empty. `tools/check-traffic-messages-ui.mjs` covers
all of it in a DOM model.
**Headers** shows General (URL, method, status, remote address, referrer
policy), then response and request headers per redirect hop, newest first.
Response headers are what the network stack received; a hop it did not report
shows the browser's copy, which says that Chromium removed its `Set-Cookie`,
`Set-Cookie2` and `Clear-Site-Data`. Each section collapses and has **Raw**
and **Copy all**; each header has **Copy**. A request sent twice, as for a
sign-in, shows the last one, and the one before as earlier headers. A hop the network stack never
reported reads "Provisional headers are shown" and says why: the request is still in progress, the HTTP cache or
a service worker answered it, it is a download, it failed first, or the
network stack reported nothing for it ([missing final blocks](../../protocol/native-network-v3.md#missing-final-blocks)).
The Cookies tab lists such a hop with the same reason, and a hop with sent
cookies but no response list with its own. Blocks load after a size and
SHA-256 check and are inserted as text. **Cookies** shows each hop's Response cookies (every attribute and the
reason a `Set-Cookie` was blocked) and Request cookies, with **Show filtered out
request cookies** for excluded ones and their reasons. Columns sort, values
truncate with the full value as a tooltip, and each row has **Copy**. A name
opens its provenance at the top of the tab and moves focus to it; Close
returns focus to the name. Provenance lists the responses that set it, the
`document.cookie` and Cookie Store calls that used it with their script position (file, line and
function from `get_cookie_provenance`, with **Show in Sources**, when the
script's source was retained), and the requests that sent it, linked by value
digest to the script write. **Show request** opens a listed request's row and
scrolls the list to it. A `document.cookie` read is listed under each
cookie name it returned, with how many reads that script position made; a read
recorded before reads named cookies, or with names past the 360-name bound or
a full table, is counted in a note, since it may hold the name without naming
it. Loaded requests are read first, then the store's
answer adds what the newest retained records hold beyond them. An empty group
reads "Not in the scanned range" unless that answer covered the whole session. Traffic has no
comparison or content-search views; General states the capture coverage.
A cookie table wider than its pane keeps the name column in place and says how
many more columns are to either side. Missing initiators and timing phases stay
explicitly unavailable. Timing lists each recorded step in words with the
milliseconds since the first one; the tooltip has the record's own name and its
nanoseconds on the capture clock.
Request signal profiles are owned by the exact selected session, request and root
event. Late responses cannot replace a newer selection or refresh. Malformed or
failed refreshes preserve only the last validated profile for that same identity
and require a full response on retry; changed or ambiguous owners clear it.
No cache, recording or throttling controls are implied, and the waterfall uses
recorded timestamps only.
The layout follows familiar [network inspection conventions](https://developer.chrome.com/docs/devtools/network/reference)
while keeping Origin Trace's own controls and Rosé Pine Moon palette.

Traffic lists every request of the session from the backend request index
(`get_requests`, [request index v2](../../protocol/request-index-v2.md)). The
ledger reads one 500-row page of the index around the view and mounts only
the fixed-height rows in view plus 8 on each side, with spacers for the rest,
so every request is reachable. Each row names its place in the whole list
(`aria-posinset`, `aria-setsize`); Arrow keys, Home and End move the selection
through rows that are not mounted yet, and a focused row scrolled away leaves
focus on the list until it returns. A request selected on another screen, by a
citation, a link or Flow, is scrolled to once when Traffic shows, unless the
filter hides it. A selected row at the foot of the list stays in view when the
inspector opens or the status line wraps and the list loses height
(`make webkit-layout-check`, case `traffic-end`). Counts, the
footer, tab chips, domain options, filters and search cover the
whole session. Newest requests come first; rows that arrive above a scrolled
viewport do not move it or the selection. Selecting a row whose records are not
all in the newest event window reads them with `get_events` from the row's first
byte offset before the inspector opens; choosing another row cancels that read.
The selected row stays selected after it leaves the newest window, and its
retained body, full target and receiver refusal are read by artifact ID, so
they do not depend on the catalog's first 50,000 records. While the index is still indexing a large
store, or counts unreadable or over-limit records, the footer says so. Until it
first answers, Traffic uses the newest network window and labels its counts that
way; a later failed read keeps the last rows. A changed filter, type, tab or sort keeps the last rows and their scroll position until the new query answers; a failed read says so in the footer and is read again on the next poll. The Rust native-event API returns separate newest general and network lifecycle
windows of up to 5,000 events each from at most the newest 64 MiB. Canvas/WebGL activity does not consume
network slots within that byte budget. That network window, including
redirect, failed, and response-completed outcomes, also supplies the inspector. Notices distinguish a capped
window from the bounded tail and label summary counts by their actual scan scope.
Sequence-gap counts (**record numbers missing**) are arrival-order high-water jumps, not a deduplicated count
of still-missing IDs after late arrivals, and queue drops (**records dropped**) may overlap them.
A gap whose payload is a producer reason identifier, such as
`native_wasm_dispatch_budget_incomplete`, is a capture limit in its own category,
not a queue drop. Both readers list every such category and reason pair as
`named_gaps` with their counts, and neither counts them in `queue_drops`. A limit marks only the surface for its category: `vm` and
`wasm` limits appear in VM Lab, `network` limits in Traffic, and fingerprint
categories in Fingerprinting. The configured sampling budgets
(`native_wasm_dispatch_*budget_incomplete`, `native_wasm_indirect_*budget_incomplete`,
`native_wasm_execution_budget_incomplete`,
`native_js_dispatch_budget_incomplete`, `native_js_dispatch_site_budget_incomplete`,
`native_guest_sample_limit` and `native_guest_browser_sample_budget`) are
sampling budgets: retained observations are exact and later ones were not
sampled. That includes the per-function and per-call-site Wasm budgets. A
renderer names a budget once each time it fills, so those counts are filled
limits, in the limit tone. The browser names each record it refuses, so the
`_browser_` reasons count lost records, in the loss tone. A
function, module, call-site, or stream refusal also keeps a compact overflow
identity up to a ring of 32, and identities past the ring are a count; those
records are not full observations. Each one-second window has its own ring
and count, and starts the Wasm budgets again; `reset_wasm_sample_budgets`
closes the window at once. See
[overflow identities](../../protocol/native-wasm-dispatch-v1.md#overflow-identities).
A record the broker refused at validation is stored as a `broker_refusal`
([broker refusal v1](../../protocol/broker-refusal-v1.md)). The backend counts
these by category and reason in `broker_refusals`. Each category is a loss
class of the status bar's gap chip, such as `3 canvas records refused`, whose
breakdown lists each reason as a reason chip with its own label and meaning.
The Traffic and VM notices show the refusals of their categories, and
Evidence's Coverage & gaps counts the refusal records in view. Signals does
not list a refusal as a signal of its category.
For a live session that records a Wasm stream, VM Lab shows the session
context's `capture_options.wasm_sampling` under its notice: the streams, the
records each window keeps, the per-function and per-call-site allowances (an
unnamed per-function allowance is the browser's 64), and the function and
module filters; a session that keeps every record says so in place of the
window and allowances. Its Reset sample budgets button posts
`reset_wasm_sample_budgets` and shows the new reset generation or the
backend's refusal, for example while capture is stopped, under the policy;
the button keeps its place at the end of the first line, and a narrow strip
wraps only between the policy's parts. It is disabled when the session has no
reset file or keeps every record, which has no window to reset, and a
malformed label is named rather than shown. The strip is
hidden for every other session.
Filter reasons (`native_wasm_dispatch_filtered`, `native_wasm_indirect_filtered`,
their `_browser_` counterparts and any other reason that ends in `_filtered`)
are sample-policy exclusions, **left out by your filter**: the execution was not
sampled and did not consume a sample slot. The notice chips, the status bar's gap chip and the Flow
timeline count them separately from sampling budgets and from reported losses.
Module backlog reasons from the next paired Brave build
(`native_wasm_dispatch_module_backlog`, `native_wasm_indirect_module_backlog`,
`native_wasm_execution_module_backlog` and `native_guest_module_backlog`) are
their own class, `VM steps not sent N times`: each count is one stream's sample window
or one guest adapter configuration, not a record, and the glossary names each
unit. `native_wasm_module_backlog`, which builds through v0.6.0 write once per
refused record, stays a reported loss counted in records.
Every other reason, including transport, input, document, module, expiry,
compiled-before-arming, capacity and parent-link reasons and any reason this
build does not know, is counted as reported lost evidence. `namedGapWords` in
`evidence_models.js` reads what each reason says and means from its shape, in
the order the session summary reads it, so a reason no list names still reads as
a sentence, and its reason chip shows the raw token under the words.
Stored-evidence native mode forwards the event poll to the bundled Rust
backend, so its windows and whole-store counts are the same answer; the app
adds only its own broker state and capture mode. Every artifact list read goes
there too, so a bare list is a cursor page of the whole manifest, as it is in a
live workspace.
A response that omits those fields is still labeled visible-window-only, and
no whole-capture count is inferred for it. Filtering
and sorting cover the whole session through the index. Rows and capture-tab controls are
reused across refreshes. New arrivals briefly accent the row edge once; pending
requests use a steady label. Reduced-motion disables animation and transitions.
Refresh preserves the reading anchor and keyboard focus. **N new requests**
counts rows that arrived while the table was scrolled away from the newest, and
returns to them. Selection survives filters and sorting; its absence from the filter is
labeled. An actually evicted selection reports that it left the retained window
instead of silently selecting another request.

Arrow keys select adjacent request rows; inspector tabs use Left/Right and
Home/End. While a request is open, Tab goes from the list to its selected tab,
and Shift+Tab goes back through the list's footer. Escape closes the inspector and returns focus to the ledger. The close
button has the same behavior. A dismissed inspector stays closed across
refreshes; selecting a request reopens it. Full URLs remain available in General
and the row menu's Copy URL, and host-only metadata never implies a captured path or query.

Collection uses a saved-request library and a template editor; it never sends
a request. Headers, Body, and Variables are keyboard-accessible request
sections, and folder settings are expandable. There is no limit on the number of
requests or folders, or on folder depth. Unsaved edits stay with the
selected item until explicitly saved or discarded, including across refresh
failures. A save the store refused reads **Not saved** with its reason; only an
answer that never arrived reads as unconfirmed.
See [API Collection v1](../../docs/product/api-collection-v1.md) for
the stored template contract.

The dark theme uses [Rosé Pine Moon](https://rosepinetheme.com/palette/), with
slightly brighter secondary labels for legibility. Appearance ([Settings](#settings)) switches to Rosé
Pine Dawn, the light variant the code views already use.

Fingerprinting starts with an Overview of active surfaces and captured Canvas
output. **Show inactive surfaces** reveals the rest of the supported families.
Surface chips open filtered Activity. Each Canvas card keeps replay comparison,
drawing calls, and evidence identifiers in expandable sections; open sections
and summary focus survive evidence refreshes. Activity opens its details pane
when an event is selected, or with **Details**. How Decoder processes a
transformation and its result statistics are likewise available in expanders
beside their controls.

Flow, Analyst and Tools keep the primary task visible and secondary
information in expandable sections. Flow's Lineage groups correlation identifiers separately from
relationship facts. Origin traces expose the recorded location as text; they do
not open a source using only a possibly reused script ID or URL, because the
trace contract lacks the execution-context/source-hash identity needed for that
link. Analyst prioritizes the editor and evidence permissions; folder settings,
storage, variables, execution limits, and history can be expanded as needed.
A script that cannot start says why beside **Run**, with focus on the field that
answers it. A run reads every stored event and artifact record, not only those
the page holds, and says how many it got. While it runs, the notice and the
history say which part it is in: reading the evidence, being sent to the runner,
or running, which it says once the runner names the run.
Tools keeps input and output visible with transformation history available on
demand. A run reads the input, or the step chosen under **Apply to**, and leaves
that choice alone, so running again gives the same answer. An operation run after
the input changed starts a new chain from it;
until then the result says it is from the earlier input.

Analyst keeps unsaved file and folder changes with their selected owners. Clicking
the same file, refreshing, or visiting another workspace preserves the draft.
Switching, creating, deleting, or moving a file away from a dirty folder requires
saving or explicitly choosing **Discard changes** first. A changed or deleted
saved owner keeps the draft and its original version visible; copy any edits you
need, discard them, then **Retry load**, which shows beside the notice while a
load or a save needs it, to review the current saved version. No
background refresh silently rebases a changed draft over another window's work.

A save acknowledgement must match the exact submitted contents and generation.
An interrupted or malformed acknowledgement triggers one readback, never another
write. The editor stays locked during that check. Verified contents are marked
saved; unresolved results retain the draft and block writes until **Retry load**.
If readback still shows the original generation, an explicit retry uses that same
generation check, so a delayed original save conflicts instead of committing
twice. Conflicts and validation reasons remain visible. There is no autosave or
persistent draft copy. Browser reload/close warns while drafts or unresolved saves
exist. One question, `hasUnsavedWork()`, covers Analyst file and folder drafts
and saves, API Collection request and folder drafts and saves, and notebook pin
drafts and library writes. The native shell asks it of the current document
before normal window close or Quit, and before it replaces the document itself:
**New Live Session…**, opening a session's live workspace, and **Continue
Offline** after a session ended. Its sheet keeps **Stay** as the Return/Escape
default; **Close Anyway**, or the named replacement such as **Start New
Session**, requires a deliberate choice for unsaved or unconfirmed changes,
including when the document cannot report its state. Stay changes nothing,
including a running session. Close or Quit during a replacement question takes
it over for the same document. Navigation invalidates an older decision. Quit
while this guard's sheet is open can reach the
delegate. AppKit aborts the Close sheet before delivering Quit; the guard cancels
that request and checks the current document in a fresh Quit-owned decision.
Callbacks that reach a still-active request coalesce without another query.
Only this guard-owned sheet permits delegation; sudden termination remains
disabled and Stay still cancels the pending Quit.
Closing can interrupt a pending save and cannot undo a save
already committed. Save and verify the result before closing. Neither warning
protects against crashes or a forced process exit.

Native acceptance requires `make app-build`, strict code-signature verification,
and `node tools/check-origin-trace-native-close.mjs` on macOS. The existing macOS
CI job runs a relocated packaged app with synthetic workspaces through actual
window close, application Quit, Stay by Return/Escape, explicit Close Anyway,
save/pending states, an API Collection draft, coalesced requests,
unavailable/untrusted documents, actual
navigation, and injected stale/timeout replies. It verifies draft/owner retention
and the expected warning before shutdown. Ordinary Quit scenarios enqueue
Command-Q through AppKit. The repeated Close/Close/Quit case defers the native
Quit action to default run-loop mode, outside the WebKit callback and any
previous termination modal loop. A smoke-only observer requires actual Quit
delegate receipt before either Stay or Close Anyway; scheduling alone cannot
satisfy the test. Stay must preserve the exact draft snapshot. The repeated case
requires exactly two queries before Stay: one for the aborted Close request and
one for the fresh Quit request. UUID traces require one query per request, the
abort/cancel transition, and fresh requests for the later explicit approved exit.
All 15 scenarios run; the repeated case
runs in five fresh processes and every attempt must pass. Per-attempt logs,
dispatch-mode diagnostics and prompt PNGs are retained in `build/native-close-qa/`
and uploaded by CI. The `--contract-only` mode checks wiring, sheet/sudden-exit
policy and trace assertions; it is not evidence of native lifecycle behavior.

### Traffic columns and filters

The columns are Name, Status, Type, Method, Initiator, Size, Time and Waterfall;
Protocol is available from the header menu. It is empty where the connection
negotiated none, as over plain HTTP, which Chromium records as `unknown`.

A header sorts its column ascending, then descending, then back to the capture
order, newest first, which the footer's **Capture order** also restores.

- **Name** is the last path segment and the query, with the host as a muted
  sublabel only when the path was captured. The full URL is the tooltip. A
  request a debugger watch rule matched carries a **Watched** chip in the
  network kind's color (the match is a network record), whose tooltip names
  the rule, or says the rule is not read here when no decode came with the
  record and the request index has not answered for the row. General then has a **Debugger watch** section: the
  rule (its place in the set armed when it matched; Watch rules shows the set
  armed now), the `request_watch_match` record's sequence, renderer and frame,
  and **Show in debugger**, which opens Sources with the debugger sidebar on
  that observation (`RebDebuggerSidebar.showObservation`). The request index
  row's `watch` names the match, so the mark survives every path that builds
  a row: the newest window, a row selected whole from it, a row read from the
  store and each later poll. The rule comes from the backend's decode beside
  the record in a row's store read, and from the index row otherwise: the
  polling window carries no decode. A request whose headers or cookies the
  capture did not keep carries **Headers lost** or **Cookies lost**, whose
  tooltip and General name the parts and why (the index row's `headers_lost`).
- **Status** colors 3xx, 4xx and 5xx apart. Failed says why in its tooltip and
  on General and Headers, in words with the net error's name and code: `Failed:
  the connection was reset · net::ERR_CONNECTION_RESET (-101)`. The names are
  those of the Chromium version `browser/config` pins. Blocked means the
  request never reached the network: Shields refused it, or the page's own
  policy or mode did, which the tooltip names (`blocked_reason`). Pending has no
  response yet, and No loader means only the renderer recorded
  the request. End lost means the request's service worker ended it but the
  renderer had reused the slot holding its start, so its outcome is unknown
  (a `service_worker_end_lost` gap). That gap names its row without a request
  ID and the network window keeps no gap records, so only the request index
  knows End lost, as it alone knows a store copy's tabs and every row's body
  answer. Each index answer, first or later, copies those facts onto the rows
  kept for selection, and the strip and inspector follow it as the table does.
  A row selected before any index answer has held it reads `Pending · not yet
  checked against the request index` on General, with the same note as the
  strip's tooltip, until one does. Finished is a memory-cache reuse whose
  resource carried no HTTP status, such as an MHTML archive resource; it
  completed. Once `response_started` arrives the row
  shows that HTTP code, and until a terminal record follows, Time reads a dash
  and the tooltip says so. A service worker race route shows what the page
  received, which the worker or the network may have answered (the records do
  not say which), and General says the browser records are the network
  attempt's.
- **Type** comes from the resource type, then the response MIME type when the
  resource type says only "other". Its tooltip has the MIME type.
- **Initiator** names a script start's innermost frame as `file:line` when the
  request index resolves it through retained source (tooltip: URL, column and
  function), else Script, Parser, CSS, Module import, Not known, Worker script,
  Worker loader or Worker, not walked from the initiator stack, Renderer without one, Service worker or
  Browser.
- **Size** is the terminal record's `encoded_data_length` (transferred) and
  `decoded_body_length` (resource), or (disk cache) and (service worker) from
  the response or renderer completion flags, or (memory cache) for a
  `memory_cache_reuse` row, whose tooltip and General coverage say Blink reused
  a resource it held, or decoded a `data:` URL or MHTML archive resource, and
  made no request. A served
  row shows its resource size only when the column is wide enough for both.
  A request stopped after its response began ends with zero lengths whatever had
  arrived, so the cell shows a dash and, when a body record counted them, the
  bytes that arrived. The sort, `larger-than:` and the footer use the same sizes:
  one that is not known sorts last and is in no total.
  Units are decimal; the tooltip has exact bytes.
- **Waterfall** draws each request from its first to its last record, lighter
  until `response_started`, over the matching requests or the selected range.
  A bar at the end of the scale is pulled inside its cell at its 2 px minimum.

Drag a column edge, or press Shift+Left or Shift+Right on a header, to resize it.
Right-click the header, or press Shift+F10 on it, to show or hide columns. The
layout is saved in local storage. A table too narrow for the chosen columns
drops Protocol, Initiator, Method, Type, Waterfall, Size, Time and Status in
that order; Name always stays. Every cell with text has a tooltip.

The timing strip above the table counts request starts in 120 buckets. Drag
across it to filter to that time range; with it focused, Right or Left Arrow
selects or moves a bucket, Shift+Arrow grows or shrinks the range, and Escape
or **Clear range** removes it. Beside a short stacked inspector the strip
waits behind the footer's **Time range** button, which shows it and hides it
again (Return or Space, or a click) and keeps focus; a set range keeps the strip
shown. A list the open Console leaves under 300 px tall does the same.
Clearing a range hides a strip the button had not opened and moves
focus to the button; a strip the button opened stays shown with focus on it.
The footer reads `M requests · X transferred · Y resources` for the whole
session, or `N / M requests` with the totals of the N listed ones while a filter
leaves some out, and then
`N sizes unknown` when the totals leave requests out: ones still open, or
stopped before the browser recorded a size. Each item
stays whole: a count never breaks across lines, and a longer item, such as a
count of traffic not recorded, wraps inside itself only when it is wider than
the footer. Where the counts cannot share a row with the footer's buttons they
take a row of their own, and an item that does not fit on the current line
starts the next. Beside a short stacked inspector, where the list has no line
to spare, the counts, the buttons and then the longer items flow as one row of
whole items instead, with no separator between the last count and the buttons.
A count's number always stays on the line of the word it counts.

A content session keeps every body whole. When the artifact receiver refuses a
body to keep its free-disk reserve, the browser still lists it and names it as
not kept, and the footer adds a line, for example `Disk reserve reached: 2,400
bodies not stored, to keep the free-disk reserve. Free disk space to keep later
bodies.` A session an older browser recorded may name that browser's content
budgets instead, as `Older content budget: N bodies or URLs not kept by the
browser that recorded this session. Current capture keeps every body whole.`

- The counts are the whole session's, from `get_session_summary`'s
  `request_content_not_retained` checks, like the count of requests beside
  them. Traffic reads the summary once in every session, a stored one
  included, so a refusal outside the loaded rows still shows, and again at
  most every 30 s while it shows in a content session or while a refusal
  shows.
- A count is exact only while nothing has arrived since the summary was read:
  it records the event poll's tag then, and in a live session a later change
  of that tag makes it `at least N` until the next read. So do a failed re-read
  (which keeps the last figure), a summary whose scan stopped at its 64 MiB
  bound, and the loaded rows before the first read answers.
- The Payload and Response tabs and the Request URL row name the same reason
  for one body; no line asks to raise a setting, since none exists.
- In the short stacked layout (an inspector stacked below the ledger in a split
  under 800 px tall) with a request open, the line becomes a one-line **Bodies
  not kept** button (or the one reason's label) among the footer's own, so the
  ledger keeps its rows. Return or Space opens the whole sentence above the
  footer; Escape, focus leaving it, a press anywhere else or closing the
  request closes it, so it never stays over the rows unasked.

The filter box matches the method, URL or host and status as literal,
case-insensitive text. `-text` excludes rows that contain it. `domain:` (with
`*` wildcards), `method:`, `status-code:`, `larger-than:` (transferred bytes; `k`
and `m` are 1,024 multiples) and `mime-type:` match exactly, and a leading `-`
negates them. Beside the type chips, **Invert** shows what the filter text does
not match, **Hide internal** hides rows whose recorded scheme class is
browser-internal, or, recorded before scheme classes, rows only a renderer
recorded for a single-label host (`chrome://resources`, `newtab`); the footer
counts them and Sources shares the switch,
**3rd-party** keeps requests whose site differs from their tab's latest
top-level document, and **Failed** keeps failed requests. Sites are the last two
host labels, or three after a short second level and a two-letter country code;
there is no public suffix list. Tab and domain filters scope everything, and a
type and a domain narrow the list together. The
tab strip shows whole chips only: chips that do not fit are listed in the
**+N tabs** menu after it, each by its whole page and tab ID, and the selected
tab always stays in the strip. A list the filters leave empty names each filter
that is on, with one **Clear filters** for all of them, and the timing strip
says that no requests match; a session without requests says whether it still
captures. The request index applies the same rules to the whole session, and
`make request-index-check` holds the two to one fixture. Filters never enable
capture, fetch anything or change a row.

## Code ownership

| Location | Responsibility |
| --- | --- |
| `index.html` | Document structure |
| `app.css` | The Rosé Pine Moon and Dawn tokens, element defaults and the window shell |
| `traffic_inspector.css` | Traffic's request table and inspector, the trace dock, the screen header and shared buttons, the Flow lineage and Evidence rows |
| `fingerprinting.css` | The Fingerprinting screen and its narrow layouts |
| `sources_view.css` | The Sources navigator, tree, editor, syntax colors, debugger column and Quick open |
| `tool_workspaces.css` | The Console panel, experiment cards, Collection, Analyst, Tools and VM Findings |
| `shell_layout.css` | The status bar, each screen's responsive layout and the sidebar |
| `traffic_ledger.css` | The Traffic ledger, its splits, footer and inspector tabs; Fingerprinting results; the Flow, Analyst and Tools hierarchy |
| `console_workbench.css` | Pane dividers, Wasm inspection states, the Console's tools and workbench, source facts and Evidence packages |
| `evidence_notebook.css` | Collection's desk, return navigation, Evidence, Float32, the investigation notebook, source windows and the Export dialog |
| `vm_workspace.css` | VM Findings and Execution, the program workspace, the owned VM debugger and VM color roles |
| `vm_workbench.css` | VM static bytecode, contextual imports, analysis packs and the docked workbench |
| `screen_polish.css` | Provenance tags, form controls and the per-screen polish of Traffic, Evidence, Sources and Fingerprinting |
| `workbench_polish.css` | The per-screen polish of VM, Collection, Analyst, the Console, Tools and dialogs |
| `control_system.css` | Shared controls and overlays, the command palette, Search all files, researcher names and invocation sites |
| `color_system.css` | The color system that applies the tokens, and the rail's minimum-height spacing |
| `app_state.js` | Initial state and DOM bindings |
| `evidence_models.js` | Evidence validation and projection, loaded before its parts: the event vocabulary and field ranges, payload and integer checks, sequence gaps and queue drops, named gaps and their chip glossary, the capture gap classes and the event window |
| `evidence_models_chromium.js` | Names of the Chromium enum values the browser records by number (cookie reasons, net errors, resource types, referrer policies, CSP directives), written from the pinned Chromium source by `tools/update-chromium-names.py` and compiled into the backend too |
| `evidence_models_vm_records.js` | Native Wasm br_table, call_indirect and execution outcome, JavaScript dispatch, JavaScript invocation and Wasm guest record decoders |
| `evidence_models_request_records.js` | Request child record decoders: request_target, request_body, response_body, header blocks, cookie lists, script cookies and memory_cache_reuse |
| `evidence_models_sockets.js` | WebSocket record decoders: the recorder's own record, opened, message log segments and closed |
| `evidence_models_responses.js` | Checks of what the backend serves: broker events and refusals, artifacts and canvas captures, the API Collection, the Origin Trace, request signal profiles and Wasm inspection windows |
| `evidence_models_requests.js` | Traffic rows from native network records: request identity, resource type, target and timing, each row's lifecycle and the child records and watch match joined to it |
| `evidence_models_vm.js` | VM findings, the request a VM view follows, the VM analysis document, owned opcode experiment records, host links and the session source join |
| `evidence_models_vm_opcodes.js` | Opcode workspace building blocks: effects, byte coverage, traversal, handlers, snapshots, dispatch samples, evidence classes, machine state and handler tables |
| `evidence_models_vm_dispatch.js` | Dispatch inventory and classification, native Wasm, JavaScript and guest rows, JavaScript dispatch arming and observed claims |
| `evidence_models_vm_workspace.js` | The opcode workspace document, nested guests, the workspace a finding opens and the handler rows VM Lab shows |
| `app.js` | Shared helpers (notices, small DOM and text helpers, the request selection reset and count, the shell status and status bar, screen routing and tab keyboard navigation), then all of startup, the one part that runs anything while it loads: the panels the screens share, the sidebar navigation, the sidebar shell, the command palette, researcher names, the notebook and the VM menus, with a call of each startup step where it runs |
| `screen_controls.js`, `app_start.js` | Startup steps that `app.js` runs once each, in order: each screen's controls, then the Console's Traffic handoff, the theme, renaming by researcher name, the first render, the poll and the VM menus |
| `evidence_poll.js` | The evidence poll: the session time origin, `refresh()` and the reads after a valid poll, the connection state and the stored window's standalone preview |
| `fingerprint_canvas.js`, `fingerprint_view.js` | Fingerprinting: the Canvas readback gallery and its bounded reads, then the read of the session's signal records and the screen's overview, request profile, detail and activity list |
| `traffic_list.js`, `traffic_requests.js`, `traffic_selection.js`, `request_inspector.js` | Traffic's application side: rebuilding requests from each poll and the list state around the rows, drawing the rows, selecting a row, and the request inspector with whole-body reads and the Evidence pane |
| `origin_trace_view.js` | The selected request's origin trace, the lookups the Flow workspace asks for and the Backtrace list |
| `source_catalog.js`, `source_window.js`, `source_content.js`, `source_deobfuscation.js`, `source_loading.js` | Sources' application side: the catalog and selection, the paged editor window and Find, drawing the code, static cleanup, and loading a source |
| `vm_lab_sections.js`, `vm_lab_workspace.js`, `vm_lab.js` | The VM screen: its reads and finding sections, the opcode workspace, and the top level with `renderVmLab` |
| `vm_states.js`, `vm_states.css` | The VM screen's [States](#states) workspace: the job, the choice of the VM and the views; its parts load before it in the order below |
| `vm_states_model.js` | The reads of `/api/recording/states`, the pages and states kept of one guest VM, and the words for its roles, without DOM |
| `vm_states_draw.js` | Small nodes, pictures of a run on a canvas, and the list that mounts only the rows in view, at any length |
| `vm_states_values.js`, `vm_states_program.js`, `vm_states_time.js`, `vm_states_steps.js` | The Values and Program views, the timeline of the values that change nearby, and the Steps view |
| `api_collection.js` | The API Collection screen and its local document |
| `local_analyst.js`, `local_analyst_view.js`, `local_analyst_actions.js` | The Analyst: its workspace model, the screen, and its folder, file and run actions |
| `decoder_tools.js` | The Tools screen: the native Decoder, JWT inspection and creation, and the Float32 tab |
| `wasm_inspection.js` | Paged Inspect: 1,000-row pages of `inspect_wasm` read as the editor moves, byte-offset location and backend Find over every row, with Cancel for the first index |
| `wasm_identification.js`, `wasm_identification.css` | The Inspect identification summary, its Details list and the Functions menu badges, all read from `get_wasm_identification` |
| `backend_map.js`, `backend_map.css` | The Backend screen: Stack by scope with cited signals, Hosts & routes with declared-only hosts, read from `get_backend_map`; citations open Traffic rows through the request index |
| `entropy_map.js`, `entropy_map.css` | Sources Map: the fixed-size canvas view, its segmented modes, summary and states; the only color tokens the map uses |
| `invocation_sites.js` | Track calls: the saved invocation site pane, byte offsets of Sources positions and the titlebar tracking chip |
| `session_panel.js`, `session_panel.css` | The live session start panel: start choices, startup, failure with Retry; the decision itself is native (`macos/SessionPanel.swift`). It also draws the titlebar **Data sharing on** label from native's state and the **Complete recording** label from the session context |
| `agent_panel.js`, `agent_panel.css` | The in-app agent dock: the bridge to native (`macos/AgentBridge.swift` answers it), the dock's shared state and elements, the head, the composer, and opening and closing; it makes the parts below, which load before it, from that shared state |
| `agent_panel_model.js` | The dock's pure models: the safe markdown subset, citation tokens and their check against retained evidence, pins, the transcript byte budget and the four permission levels with the words consent shows; `RebAgentModel` for `tools/check-agent-panel.mjs` |
| `agent_panel_choices.js`, `agent_panel_session.js` | Provider, payment, model and permission choices and the disclosure of what leaves this Mac; the session with native: status and data sharing, model lists, CLI sign-in checks, accounts, consent, turning on and off and changing the level |
| `agent_panel_loop.js` | The LangGraph bundle per provider (built from `agent-runtime/`), the CLI runtime for Claude and Grok subscriptions, what the local transcript keeps, and the events the graph and native send |
| `agent_panel_transcript.js`, `agent_panel_tools.js` | The windowed transcript: rows from the markdown subset with verified citations and colored code, and earlier rows from the local transcript; tool call rows and the Allow once or Deny card |
| `agent_panel_menus.js`, `agent_panel_surface.js` | The More menu, the Info and Clear sheets and the provider and model picker; the centered states: loading, the messages when the agent cannot turn on, setup, consent and the empty conversation |
| `request_stack.js` | Initiator tab: the native request or navigation call stack and task chain from `get_request_stack`, opening Sources at a frame, and the initiator chain |
| `command_palette.js` | The ⌘ / Ctrl + K palette: provider registry, matching, ranking and caps, and its dialog controller; `app.js` supplies the built-in providers |
| `count_text.js` | The word that agrees with a count (`1 frame`, `2 frames`): `countText` writes both, `countWord` only the word. Every screen and the Flow graph worker use it |
| `evidence_package.js` | The Evidence screen: its list, record inspector, ranges, exact opens and the metadata package panel |
| `evidence_observations.js` | The Evidence observation model, without DOM: request, parent and context groups, the exact parent of a record, artifact references, decoded fields and the filter's words |
| `evidence_records.js` | Exact reads of stored records for Evidence, the notebook and cross-references: a record by identity, the range around it, the first record that names an artifact, and a request's own records |
| `evidence_chips.js`, `evidence_chips.css` | The shared [evidence chips](#evidence-chips): count, reason and evidence-class chips with their panels, keyed reconciliation, limits, empty states, notices, count grouping and session-relative evidence time |
| `pane_layout.js` | Shared pointer and keyboard pane resizing, responsive constraints, and local size preferences |
| `traffic_view.js` | Native request ledger cells (name, type, size, status, initiator, waterfall), request body record wording and artifact reads, the General coverage view, the stacked split, and the saved-capture export document |
| `traffic_view_rows.js` | Row ordering, the read block and its mounted rows, request index rows in the row shape, selection, and URL/method/status/name search |
| `traffic_view_coverage.js` | Header coverage of the rows: missing final blocks and cookie lists by reason, possibly dropped records, what a row lost, and the footer's count of the rows that lost something |
| `network_scope.js` | Counted browser-internal exclusions and the reversible browser-internal view filter |
| `request_tabs.js` | Each Traffic row's tabs from tab sets and request tab links, tab page names and rows without a tab |
| `traffic_body_view.js` | The code view of retained bytes that Response and a WebSocket message share: pretty print, wrap, hex windows, copy and find |
| `traffic_messages.js`, `traffic_message_list.js`, `traffic_messages.css` | A WebSocket's state in words, its General section and the Messages tab; the list of any number of rows, read and mounted near the view |
| `traffic_headers.js` | The Headers tab: hops from native header records, checked block reads, Raw and copy |
| `traffic_cookies.js` | The Cookies tab: checked cookie list reads, request and response tables, filtered-out cookies, sort, copy and name provenance |
| `traffic_payload.js` | The Payload tab: query parameters, the parsed and source request body, find and copy, and Capture details |
| `traffic_payload_model.js` | The Payload tab's toggles and body model: query pairs, multipart parts, binary detection, source rows, the JSON tree and Find counts, without DOM |
| `traffic_index.js` | The request index client: the read block's rows, totals and facets, a selected row's records from the event store, and the command palette's search |
| `traffic_filter.js` | The filter grammar, Invert, Hide internal, 3rd-party, Failed and the time range over the newest window, mirroring the request index |
| `traffic_columns.js` | Column widths, hidden columns, the header menu, saved layout and fitting columns to the table width |
| `traffic_overview.js` | The timing strip and its pointer and keyboard time-range selection |
| `traffic_copy.js` | The row menu (right-click, Shift+F10 and the strip's Copy): Copy URL, Copy as cURL and Copy as fetch from the row's HAR entry, and Export HAR… |
| `evidence_names.js` | Researcher names: exact identities, the closed names document, its Analyst-library store, the inline rename editor and the command palette provider |
| `wasm_function_names.js` | Wasm function names in Inspect, the Graph and its function list, Flow cards, Initiator frames and cross-references: inert name spans, the F2 and Rename entry points, and in-place refresh after a rename |
| `captured_client.js`, `captured_client_templates.js`, `captured_export_formats.js` | Saved-capture identity and the client-project/HAR/SDL generators of the offline commands, of which the app uses the JSON reader and the SDL conversion; the templates file holds the project's fixed Go sources and README |
| `captured_export_dialog.js` | The local Export dialog: the backend's HAR of Traffic rows, and a local introspection file as SDL |
| `source_tree.js` | The Sources navigator: frame, group, origin and folder model, hand-parsed non-special URLs, mounted-window rows, keyboard, type-ahead and filter; `app.js` supplies the catalog and the open path |
| `debugger_sidebar.js`, `debugger_sidebar.css` | The Sources debugger sidebar: its section registry, the controller and its reads of `get_native_debugger`, and the Pausing section; its parts load after it in this order |
| `debugger_sidebar_records.js` | What a record or answer says, without DOM: counts, sizes and times as text, a record's identity and words, and the checks that keep a malformed record or answer out |
| `debugger_sidebar_dom.js` | The sidebar's nodes, notes and flags, a replacement that keeps focus between polls, and the virtual listbox Threads and Observations share |
| `debugger_sidebar_threads.js` | The Threads section: Console documents, workers and observed frames, their list view, and the observed-frame scope of Observations and Sources |
| `debugger_sidebar_watch.js` | The Watch rules section: the armed and kept sets, and the form that arms them through the Console's live connection |
| `debugger_sidebar_observations.js` | The Observations section: records per kind and frame, older pages, how much of the store they cover, a record's details and stack from `get_request_stack`, and its links into Sources and Traffic |
| `debugger_sidebar_mount.js` | Registers the built-in sections and mounts the sidebar with the Sources workspace's hooks; it loads last of the sidebar's files |
| `debugger_pause.js`, `debugger_pause.css` | The pausing debugger experiment: its five sidebar sections (Pause, Breakpoints, Call stack, Scope, Watch), their `native_debugger_action` commands and the title bar's **Pausing debugger on** label |
| `wasm_diff_view.js`, `wasm_diff_view.css` | Compare with: the module picker, status filters and paged function match table read from `/api/wasm/diff`, with jumps to Graph on either module |
| `wasm_comments.js`, `wasm_comments.css` | Wasm function and instruction comments: reading them for the modules on screen, following the annotation store, the editor and the `;` key, and the styles of the comment and carry dialogs |
| `wasm_carry.js` | Carry annotations between two compared modules: the dry run, its report and the confirmed copy |
| `value_flow_view.js`, `value_flow_view.css` | Trace value: the Inspect row it follows, cancellable paged value-flow reads, the seed-rooted tree of sources, sinks, paths and callers with offset links, a virtual row window and the role marks on Inspect rows; the analysis is `../origin-trace-backend/src/wasm_value_flow.rs` and `wasm_value_slice.rs` over `wasm_def_use.rs` |
| `xrefs_view.js`, `xrefs_view.css` | The cross-references dock: selection following, the paged and virtualized list, and links to existing rows; the projection is [`/api/xrefs`](../../protocol/http-api.md#cross-references) in `../origin-trace-backend/src/xrefs.rs` |
| `source_search.js` | Search all files: the paged, cancellable client of the backend's artifact search, coverage notes and the results panel; `screen_controls.js` supplies the catalog's text kinds, names and the open path |
| `source_syntax.js` | Source documents (the sparse line index, windows and chunked Find), source names, display formatting and the inert hex view for Wasm and guest bytecode artifacts, without DOM or application state; its parts load after it in this order |
| `source_syntax_mapping.js` | Offsets between an original and the text shown for it: window rows mapped to original lines, the whitespace-only layout map and derived segments in UTF-16 units |
| `source_syntax_pretty.js` | The in-page pretty printer for JavaScript, JSON, CSS and markup, which changes only whitespace |
| `source_syntax_tokens.js`, `source_syntax_highlight.js` | Bounded tokenization: token kinds, a source's language and the JavaScript and JSON lexer; the CSS, markup and Wasm lexers and the highlighter that colors a window from saved lexer states |
| `source_format.js` | The backend layout client (whole bodies and 1,000-line Sources pages) and its whitespace-only mapping to the displayed evidence |
| `code_view.js` | The code view Payload, Response, Native Console, Analyst and the agent panel share: Sources colors, rows mounted near the view in blocks of at most 200 rows and 64 KiB, find marks drawn per block from a whole-document count, 256 KiB hex windows, layouts with raw ranges and the colored textarea editor |
| `native_console.js`, `native_console_completion.js` | Disposable browser console controls and local built-in API completion; the live document the debugger sidebar arms rules through |
| `native_console_transcript.js`, `native_console_results.js`, `native_console_document_start.js` | The Console's parts, loaded before it and made from its shared state as it loads: the windowed transcript, the result rows with their inspectable values and page messages, and the document-start experiment |
| `../origin-trace-backend/src/app.rs`, `evidence.rs` | Loopback HTTP routing and bounded evidence reads |
| `../origin-trace-backend/src/workspace.rs`, `analyst.rs`, `workspace_lease.rs` | Workspace contracts, explicit analyst execution, private durable replacement |
| `../origin-trace-backend/src/decoder.rs`, `origin_trace.rs`, `vm.rs` | Native decoder adapter, trace projection, and VM analysis |
| `macos/OriginTraceApp.swift` | The application delegate's launch, termination and configured stores, and the `reb://` route list that checks under `tools/` read |
| `macos/OriginTraceApp+Menus.swift`, `+Settings`, `+SessionReview`, `+LiveSession`, `+Navigation` | The application delegate's menu bar, Settings window actions, review of an ended session, live session start, and navigation delegate with the packaged app smoke checks |
| `macos/LocalContentHandler.swift`, `+APICollection`, `+AnalystWorkspace`, `+AnalystRunner`, `+Artifacts`, `+RequestSignals` | The offline workspace's `reb://` scheme handler and each group of its stored-evidence answers |
| `macos/NativeUIURL.swift`, `SchemeTaskRegistry.swift`, `EvidenceStores.swift` | The `--ui-url` check, the scheme tasks in flight and the store set the handler reads |
| `macos/AgentCore.swift`, `AgentProviderProxy.swift`, `AgentMCPClient.swift`, `AgentSession.swift`, `AgentTranscript.swift` | The in-app agent's native half: providers, permission levels, prompts and the tool gate; the provider proxy; the `reb-api mcp` client and its session; and the local transcript |
| `macos/AgentCLI.swift`, `AgentChildProcess.swift`, `AgentCLILocator.swift`, `AgentCLIStatus.swift`, `AgentClaudeDriver.swift`, `AgentGrokDriver.swift` | The Claude and Grok subscription loops: shared turn handling, the process group child, finding the CLI, its sign-in status, and each CLI's driver |
| Other `macos/` files | Native shell parts, evidence readers, and helper processes |

The browser scripts load in the order declared in `index.html`. They use the
same page scope so the native shell and browser development path share one
implementation without a bundler. `evidence_models.js` and its
`evidence_models_*.js` parts contain evidence validation and projections, and
checks that run them outside the page read them in that order through
`tools/evidence-models-source.mjs`; `source_syntax.js` and its parts own source
display algorithms. Live refresh and DOM updates belong in the application
script, which is split by feature. Every part but `app.js` loads just before it
and only declares functions, constants and state, using nothing that `app.js`
or a later script defines; `screen_controls.js` and `app_start.js` also
declare startup steps, each a function that holds startup statements unchanged.
`app.js` is the one part that runs anything while it loads: all of startup, in
order, calling each step once where its statements belong, so no other task can
run in the middle of startup. `make native-only-check` fails when another part
registers an event listener, timer or observer while it loads.
[`tools/research-ui-app.mjs`](../../tools/research-ui-app.mjs) names these files
in load order for the checks that read production code by text. The native
scheme handler, packaging script and backend `UI_ASSETS` explicitly list shipped
assets.

The stylesheets apply in the order `index.html` links them: `app.css` and
the stylesheets listed right after it above, in that order, then the feature
stylesheets. `app.css` and those listed after it were one stylesheet split at
section boundaries, so a later rule still overrides an earlier one of the same
specificity: add a rule to the file that holds its screen's section, and move
a rule to another file only where the cascade order stays the same.

Traffic shows every native request row independently; host, method and time
never merge rows. A row is hidden only by an explicit, counted, reversible
filter: **Hide internal** in Traffic, shared with Sources' "Hide browser-internal",
covers `chrome:`, `devtools:` and other internal schemes
([native network v3](../../protocol/native-network-v3.md)), and the footer
reports what capture excluded, including memory-cache reuses past a renderer's
budget ("N memory-cache reuses not recorded") and, apart, those in SVG images
or popups that no tab owns. The rows marked **Headers lost** or **Cookies lost**
are one footer button, such as **Headers lost in 31 requests**, so the footer keeps
its size: it counts every such row that matches the filters (`headers_lost` of the
[request index](../../protocol/request-index-v2.md)), and opens a breakdown below
it (Space or Return; Escape closes it and returns focus) of how many requests lost
which part and why (no record of it arrived, a download, too large, past the limit
of an older browser, a full queue, no file storage or no HTTP address). Header
blocks and cookie lists that arrived too late to belong to a request are on no
row, so they have a line of their own and are not in the count; with no row
marked the button names them. Each line's tooltip has the recorded names;
`get_session_summary` also counts the requests that sent no headers by design.
Sources reads retained artifact bytes only. A failed
refresh preserves the last valid catalog, and a detached pending load is
cancelled and cannot restore obsolete source text. Artifact loads, including
Canvas previews, have no deadline: they show bytes read so far and can be
stopped, and a stopped or failed load can be retried explicitly.

## Validate

```sh
make lint
make check
make e2e
```

UI changes also require interaction through the native app. Run the complete
[quality gate](../../CONTRIBUTING.md#quality-gate) before handoff, including app
build and signature verification when packaging changes.

See the [Origin Trace reference](../../docs/product/origin-trace-reference.md)
for workspace behavior, limits, command-line options, and evidence guarantees.
Versioned wire and storage contracts belong in [`protocol/`](../../protocol/).

### Rendered UI acceptance

```sh
make rendered-ui-check
```

This runs the packaged app, not a browser. `tools/check-origin-trace-rendered-ui.mjs`
copies `build/Origin Trace.app` to a temporary directory, verifies its signature,
and starts the bundled `OriginTraceBackend` on loopback with a bounded synthetic
session: the `make e2e` demo stores, 72 native network rows, a 400-line retained
source, a synthetic guest bytecode buffer, Wasm dispatch and guest events
emitted by the real C++ encoders (`build/reb-native-wasm-dispatch-golden` and
`build/reb-native-wasm-guest-golden`), and debugger observation records. Captured strings and bytecode include
markup that would execute if it were inserted as HTML.

The hosted XCTest bundle in
[`tools/origin-trace-rendered-ui`](../../tools/origin-trace-rendered-ui/) is
injected into that app (`TEST_HOST`) through an `.xctestrun` description. It
drives the production window and WKWebView with native AppKit pointer and key
events, and reads layout only through `probes.js`. At the default 1180×790
window and the enforced 760×560 minimum it checks:

- Traffic: retained rows, list scrolling to the last row, request selection and
  the detail pane; default and fitted columns, cell tooltips, Size and the
  waterfall from recorded lengths and timestamps, the timing strip from the
  keyboard and the column menu from Shift+F10; Payload's query, JSON tree from
  the keyboard, source and Capture details;
- Sources: a retained artifact rendered as literal text and scrolled to its end;
  with a Wasm module open, narrowing from 1180×790 to 760×560 and back keeps the
  toolbar commands on one uncovered row with no blank band;
- Investigation navigation: Back appears after a screen change, Alt+Left returns
  to the selected request, and Forward reopens Sources;
- VM: the opcode workspace for the guest artifact shows the native guest row
  with its wide instance identity, and the physical artifact never claims a
  guest PC;
- a WebSocket: Messages lists 500 messages with only those near the view in the
  page, End opens the last one inside the pane, Escape closes it first, a lost
  segment and a connection Shields refused say so, and other requests keep their
  own tabs;
- native-only coverage: Traffic offers only General, Headers, Payload, Preview,
  Response, Cookies, Initiator, Timing, Signals and Evidence with no content
  search or Compare; a retained response body is inert colored text on
  Response, pretty prints, and is a JSON tree on Preview, reached by arrow key;
  Headers shows a content-session request's retained blocks, Raw view and
  markup as text, and says why a metadata-only request has none; Cookies shows
  its response and request cookies, a blocked cookie's reason, filtered-out
  cookies on request and a name's provenance to its script write; Export offers only local-file
  SDL and says why; golden and hostile guest bytecode render as an inert hex
  view with an unclipped kind icon;
- keyboard order and visible focus for 30 stops (Option+Tab when Full Keyboard
  Access is off, as in Safari), and Shift+Tab reversal;
- no removed CDP control or markup anywhere in the shipped screens;
- cross-references: the dock opens with X, follows the Traffic selection, lists the
  recorded initiator and lifecycle links, and keeps arrow keys, the filter shortcut,
  Escape, truncation and the light theme usable at both window sizes;
- the debugger sidebar: sections in order with Pausing stated as the reported
  availability and no pausing control, rows mounted by view, inert captured
  event types, keyboard focus on the Threads list, an observed frame scoping
  the Sources tree and Observations, a listener record opening its site in
  Sources at the exact line and column, the light theme, Escape, and no read
  while closed.

Layout checks reject horizontal page overflow, controls cut off by a
non-scrolling ancestor, controls covered at their hit-test point, overlapping
controls and text clipped without an ellipsis or line clamp. No captured value
may execute or become an element. Screenshots are written to
`build/rendered-ui-qa/screenshots`; inspect them as well as the result. The
check needs macOS and full Xcode (XCTest); it uses `DEVELOPER_DIR` or the
selected Xcode without changing the global selection. Run one case with
`node tools/check-origin-trace-rendered-ui.mjs --only test4VmNativeGuestRows`.
The window becomes active while the check runs. It does not exercise a live
browser capture.

### Interface styling

The shared shell uses Rosé Pine Moon, or Rosé Pine Dawn under Appearance, with
thin pane dividers and semantic selection accents. Dawn's accents are too faint
for text on its own base, so the light theme darkens each one, keeping its hue,
to at least 4.6:1 on every panel.

Every color keeps one meaning on every screen. The tokens sit at the top of
`app.css` and the rules that apply them in `color_system.css`:

| Meaning | Colors | Where |
| --- | --- | --- |
| Resource and evidence kind | scripts foam, WebAssembly and VM iris, dynamic code gold, requests and network records rose, documents pine, sockets gold; styles, images, fonts and media neutral | Traffic row markers, Type and waterfall bars, the Watched chip (a `request_watch_match` network record); Sources file icons; Evidence categories; the Flow graph cards |
| HTTP verb | POST, PUT and PATCH gold, DELETE love, GET, HEAD and OPTIONS neutral | Traffic Method and the selected request |
| Status | 2xx plain text, 3xx iris, 4xx gold, 5xx and failures love | Traffic Status and the selected request |
| State | ready foam, busy or limited gold, failed or unavailable love | session and availability tags, notices (as a faint wash), the status bar's loss and sampling counts |
| Fingerprint family | Canvas rose, WebGL iris, Web Audio gold, device and layout foam, Storage pine, WebRTC love, Permissions and Runtime neutral | Overview cards, Activity filters and rows, Evidence categories |
| Evidence class | observed foam, inferred iris, correlated pine, heuristic rose, unknown gold, contradicted love | VM handler listings |

The kind colors follow the Flow graph, so a script is foam wherever it
appears. Rows that need no attention stay neutral: a successful GET reads as
plain text, and color marks what to look at.

Traffic uses independently scrolling ledger and inspector panes. Compact
resource filters stay visible below search and wrap within narrow windows. Selected-field actions sit beside the evidence on wide windows
and below it on narrow windows. Session
counts come from loaded requests, and sample evidence stays visibly labeled.
Keep labels at least 10 px. Sources file icons take their kind color at low
strength (JavaScript foam, WebAssembly iris, JSON rose, HTML pine, the dynamic
group gold) while folders, origins, frames and source maps stay neutral. Code is the exception: Sources and the
Native Console color code like the Rosé Pine Moon VS Code theme (Rosé Pine
Dawn in light mode), with the colors and styles VS Code renders for each token
(there, `JSON` is an italic variable and `stringify(` a plain function call), its
six bracket pair colors, editor colors and Menlo 12/18 px. Each kind keeps its
hue but takes the app's accent for it, so every token reads at 4.5:1 or better on
the editor, its current line and a panel in both themes; the Analyst editor, the Traffic Payload and Response
code views, and the agent panel's fenced code and tool arguments and results
take the same editor colors and font. Payload, Response, Native Console,
Analyst and the agent panel use one code view (`code_view.js`) with the Sources lexer
and theme; Analyst colors its text behind the textarea, which keeps editing. With macOS Increase Contrast, comments and
punctuation go a step further. `node tools/check-source-format-ui.mjs` (part of
`make lint`) pins the token kinds, their accents and that contrast.

Tool workspaces put the next action before implementation details. Decoder
controls follow input, transformation, and result order; chain editing stays
beside the step list. JWT test-token creation is an optional disclosure below
inspection. Use the interface font for instructions and labels, and monospace
for captured values, code, and identifiers. Empty states explain how to begin.

Flow (formerly Backtraces) lets the researcher select a captured request, load
its recorded predecessors in the Lineage pane, and select a row to inspect event
identifiers, values, and source under **Details**. Empty traces show a next
action rather than a graph or coverage meter. Gaps and shared-identifier
matches remain explicit. Refresh failures retain the previous trace, and arrow
keys move between trace rows. The session's flow graph, the selected function's
CFG and the tracked-call timeline sit beside it ([Flow workspace](#flow-workspace)).

Fingerprinting is a first-class session workspace for Canvas, WebGL, Web Audio,
device, layout, and WebGPU APIs, Permissions, Storage, WebRTC, and Runtime activity.
Rendering is the primary view: an eight-card surface overview reports event
count, distinct operations, and the most active operation before the Canvas
readback cards.
Each card separates exact captured output, replay availability, ordered drawing
functions, and stable evidence identity. The explicit development demo
reconstructs both images locally from its visible, bounded call sequence; it
does not present those pixels as native capture. A live readback lists up to 128
supported Canvas operation names observed earlier in the same renderer stream.
When the session explicitly enables Canvas image capture, the exact bounded
`toDataURL` result is shown as captured output. The gallery lists every
readback, newest first, 24 to a page; **Newer** and **Older** move between
pages and keep focus on a page control. Only the visible Rendering gallery
loads previews, and only for its current page, so retained preview text
follows one page, not the session. A preview of any encoded size loads whole
and is verified against its SHA-256. Omissions remain labeled without
refetching on every refresh. Unchanged polling retains the same cards, native
disclosure controls and admitted image nodes, including across pointer press
and release. Changed render inputs or exact source ownership invalidate that
reuse; updated disclosures preserve their expanded state and focus.
At most two unfinished preview reads are allowed,
including retired reads whose fetch or response-body/reader cancellation has
not settled. Header/body errors remain visible immediately; explicit retries
do not bypass cancellation credits. A read has no deadline: its card shows
the bytes read so far and a **Stop** button, which keeps the read's slot until
the fetch settles. Stopped and failed reads expose an explicit Retry preview
action.

Activity, leaving Signals, changing the visible page or readback scope, catalog
replacement/emptying and catalog failures retire obsolete preview ownership,
abort pending reads and remove image sources from the gallery DOM. Late
responses cannot restore retired payloads. Artifact metadata and immutable
files remain available; an empty live catalog still reflects its actual empty
metadata window. Sources previews and verified analysis results keep their
independent budgets and identity checks.

Before assigning any captured image to `img.src`, the UI separately admits a
narrow static PNG profile: non-interlaced 8-bit RGB/RGBA, at most 4096 pixels per
axis and 4 Mi (4,194,304) declared pixels per image. At most 16 Mi (16,777,216)
declared pixels are mounted across the current gallery, with newest captures
first. The UI checks canonical base64, signature, chunk framing/CRC, a single
first IHDR, consecutive nonempty-in-total IDAT data and a final empty IEND with
no trailing bytes. At most 256 chunks are inspected. Only optional fixed-size
sRGB, sBIT and pHYs metadata is admitted, once each and before IDAT. Other chunks,
including animation, compressed profiles/text and unknown extensions, produce
an explicit unsupported-preview reason; the original evidence is unchanged.

The producer retains bounded `data:image/*` output, so this intentionally narrower
preview policy can omit valid captured images, including JPEG, WebP, other PNG
profiles and PNGs carrying embedded color profiles. Unsupported previews retain their exact text
inside the existing text budget and do not cause automatic refetches. Scope
changes release that text normally. A browser decode failure is labeled without
changing stored evidence; errors from detached images or retired owners cannot
poison the current preview. Image admission follows the exact current artifact
owner, and old DOM sources are removed before new sources are assigned.

These checks bound admitted declared dimensions and mounted pixel counts. They
do not inflate IDAT, validate its compressed contents, measure decoder allocations,
or bound JavaScript heap, native decoder caches or process RSS. Removing `src`
does not prove immediate decoder-memory reclamation. Browser/native interaction
and decoder behavior need separate rendered validation; giant-header fixtures
must remain inert. The profile follows the [PNG specification's structure and
chunk rules](https://www.w3.org/TR/png-3/). The native capture still does not retain
drawing arguments or a canvas object identifier, so local replay remains
unavailable and the earlier-call relationship stays renderer-scoped.

The event poll holds the newest 5,000 events of every kind, so Fingerprinting
reads its own records when that window does not reach the start of the store:
the filtered `get_events` for the eight families' `api_call` and `property_read`
records, newest page first, then only what each later poll added. The read
starts when the screen opens. Until it ends, the notice says how much was read
and an unread count is `…`; "none captured" appears only after a finished read.
A failed read says that older events are missing and is tried again. Records the
harness writes about itself or for the Debugger, such as `capture_stream_end`
and `listener_dispatch`, share a family's category but are no fingerprint
activity and are left out; Evidence lists them.

The fingerprint workspace scopes Rendering and Activity to a captured browser
tab, all tabs, or explicitly unattributed events. Chips, rows and details name a
tab as Traffic does, by its page, with the browser's own ID in the tooltip. A tab
Traffic has no request of goes by that ID (`Tab 305`), the value `get_events`
filters by. Chips that do not fit are in a menu, as in Traffic. The
selected tab is a stable top-level frame-tree identifier; renderer events
without a live frame context remain unattributed instead of being guessed from
process ID. Activity keeps native probe operations newest first, calls out newly
arrived rows, preserves the reading position while older rows are inspected, and
draws 500 matching operations at a time; **Newer** and **Older** reach the rest.
Latest jumps back to the top and marks the scoped new rows seen. The Stop probes
button disables the native session through the local broker without closing the
browser. Clear events is available after capture stops, requires confirmation,
and truncates only this session's event, trace, and request-profile stores. Each
of the two shows only while it can act. One
capture action runs at a time: while it does, its button stays, disabled, and the
notice says so, and an event poll that overlapped it is discarded and read
again, so it cannot restore pre-stop or pre-clear evidence. A refused action, or
one with no answer within 15 seconds, stays in the notice until the next action.
A session with no fingerprint activity shows the notice alone, which says why.
When the backend stops answering, both controls are withdrawn until a valid poll
reports them again. Canvas artifact files and other saved files remain on disk.
Detailed identifiers stay behind a disclosure. The captured-tab buttons are
historical evidence, not an open-tab count. The status bar's gap chip separates
missing record numbers of a process from reported queue drops, since a gap report
can describe the same missing numbers. It counts filled sampling budgets,
filtered steps, module backlogs and reported capture losses separately, with
their categories, and never adds them to queue drops.
The custom browser observes generated Web IDL callbacks for a selected native
allowlist across all eight families, in addition to the lower-level Canvas,
WebGL, and Web Audio hooks needed by internal Blink paths and selected V8 Math,
Intl, and timezone hooks. Generic DOM bindings retain only measurement and
capability members, preventing ordinary page rendering from overwhelming the
timeline. Generated non-Canvas and V8 probes retain the first observation per
call site in each capture session, while lower-level Canvas drawing hooks keep
their renderer order for readback inspection. Coverage is broad but
intentionally does not claim every browser API.
Request link view separates observed parent chains from same-context
correlation and exposes zero-count families instead of hiding coverage. The
view never claims that an observed value was transmitted or that a particular
fingerprinting vendor produced the activity.

Sources navigation lists every retained Captured artifact (`source_tree.js`).
The catalog is read forward from `get_artifacts` in 5,000-record pages; a
one-record probe carries the ETag and a manifest that only grew is read from its
last boundary. The first 50,000 records of every kind are read in manifest
order, for Traffic, Evidence and packages; after them only the kinds this catalog
alone supplies are read (`kind=`), so request records cannot push a script out.
Loading stops at 100,000 sources with a notice. A stored session reads the same
pages from the bundled backend. The tree reads
**top**, then one row per frame, then the **Workers** (no frame),
**Dynamic (eval / new Function)**, **WebAssembly** (modules compiled from bytes
and their guest artifacts), **Extensions** (by extension ID) and **Browser
internals** groups, then origins, folders and files. The frame seen first is
listed first, other frames by name. A frame is named by its page: the Console
document URL when the Console listing has one, which also marks top-level
documents, and otherwise the URL of its first document artifact: a retained HTML
response or an eval or Wasm artifact. As Traffic names its tabs, a frame that
shares its host with others goes by the file or path that is its own
(`many.html?i=12`, `/tabs/index.html`) and a page at the root by its host
(`127.0.0.1:8080/`); the tooltip has the whole URL, the tab when Traffic's loaded
requests tell it, and the count of further documents. A frame with no document
reads `frame · <host>` from its first source. Extension and
`chrome://` hosts are read by hand because their URL origin is `null`; browser
internals start collapsed. A folder chain with one folder child reads as one row
(`a/b/c`). Files show their plain name, eval code `VM<id>` as in DevTools, with
a mask icon tinted by type and the two-letter kind code kept as its text. The
artifact ID, written `#14`, is in the muted meta column, where a folder shows
how many files it holds, and in the tooltip and Details. The name
takes its width first; an ID that does not fit in what is left loses its leading
digits, which neighboring IDs share, and a navigator narrower than 200 px hides
it. Same-named siblings add a muted query, session, tab or frame suffix, or their
artifact ID when nothing else differs, which then leaves the meta column. A page
at the root has no file name and goes by its host here, in the editor tabs and in
**Open file**. The name shortens before that ID does,
and a tab, frame or session number that does not fit loses its leading digits. Extension names are not captured, so
extensions show their ID.

Only rows near the viewport are mounted; the focused row stays mounted while
scrolled away. One row is in the Tab order. Up/Down move through rows, Right
opens a branch or enters its first child, Left closes it or returns to its
parent, Home/End reach the first/last row, PageUp/PageDown move a viewport less one row, and typing a name moves to the next
row that starts with it (repeat a letter to cycle). Modified arrows keep their
browser/history meaning; Enter/Space keep native button activation. **Filter
files** above the tree matches file names, URLs and artifact IDs and shows each
match with its folders; Down enters the tree and Escape clears it. Expansion
under a filter is separate, so clearing it restores the saved expansion.
**Expand all** and **Collapse all** act on the current view. Expansion is kept
for the app session. Focus and the open document are separate: collapsing a
selected file's ancestor never reads source bytes or runs analysis. Catalog
refresh keeps keyed rows, focus and the first visible row in place, returning a
removed focused row to its closest surviving ancestor.

Every retained source has a row; only what the row shows is shortened. A name is
cut at 512 characters and a tooltip's URL at 4,096, with its full length beside
it. Folders stop after 16 levels, and once the tree holds 400,000 entries
(counted before one-folder chains collapse, which 20,000 sources cannot exceed in
any folder layout) a file is listed under its origin without its folders. A
notice above the rows counts both. Selection markers are withheld when the
catalog is capped, a source identity repeats, or two records share the selected
ID. Empty path
segments remain distinct, explicitly labeled folders. **Open file** lists the
first 200 matches: Up/Down and Page Up/Page Down choose a row while typing stays
in the field, Enter opens it, and Escape, Tab, a press outside or leaving Sources
closes it. These limits do not evict open source text, change captured
evidence, or relink documents.
Find searches the selected document's owned retained text, independently of
which lines are mounted. It uses a case-insensitive single-line literal of at
most 512 UTF-16 code units. Multiline pastes are refused before the browser can
join their lines. Enter advances and Shift+Enter goes back through every
match, including late matches in minified lines and after line 20,000; a `+`
stays on the count until the background count ends (see Find in Sources
below). Search never fetches more bytes or runs an analyzer. Complete text, retained prefixes, lossy displays and unavailable or
evicted previews have separate coverage labels; an incomplete negative is never
reported as absence from the complete source. Loading/truncation notices are
excluded. Pretty/Deob Find names the retained display representation, with
transformation completeness separate from search coverage.

**Search** beside **Captured** in the Sources navigator searches the text of
every retained file at once, for the string constants, endpoint paths and magic
numbers that are usually the first thread to pull. The query is one line of
text, case-insensitive (Unicode simple case folding, as Find folds) unless
**Match case** is on. With **Regex** it is a regular expression in the Rust
`regex` syntax: that engine's matching time is linear in the text whatever the
pattern, so a crafted script cannot make a search backtrack. Typing retires the
running search at once and searches again after a short pause; Enter searches
immediately. The command palette's **Search all sources** entry opens this view
with its query and runs it; typing in the palette never reads artifact bytes.

One request to the backend's artifact search (`search_artifact_text`,
[`reb-artifact-search-v2`](../../protocol/http-api.md)) covers every text kind
the Sources list shows. The backend reads each file whole, whatever its size,
verifies it against its SHA-256, searches the files on every core and counts
every match exactly; nothing is skipped for size and there is no deadline.
While it runs the status line shows the elapsed seconds and **Cancel** (or
Escape), and a cancelled or replaced search stops the backend's work. The
results then name the exact total and the files that hold matches ("4,812
matches in 37 files · searched 40 of 40 files"). The first 200 matches are
shown, and **Show the next 200 of N remaining matches** at the end loads the
next page: the backend kept the count, so a page reads only the files it lists.
WebAssembly and guest bytecode are not text; a note names how many there are,
and Find in their Hex or Inspect view searches every byte or row. A note also
names every file that could not be read or verified (search again to retry) and
every file that is not valid UTF-8, where a miss is not proof of absence.

Results are grouped by file with the tree's type icon, its name, its artifact ID
(never cut, since files at one URL differ only there), exact match count and URL. Each
match shows `line:column` and up to twelve characters before it on its line,
with the match marked; captured text is inserted as text nodes. Arrow keys move
through the matches (Arrow Down from the field enters them, and from the last
match reaches the next-page control, after which focus lands on the first new
match), and Enter or a click opens that file at the match: the same Sources
selection as the tree, revealing the line and marking the match like Find.
Opened from Sources, the previous view becomes a Back stop, so Back returns to
the results with their scroll and focus. A file that changed or left the
catalog after the search is refused rather than reopened.
`node tools/check-source-search.mjs` (part of `make check`) exercises the
controller, paging, cancellation, coverage notes, the panel's keyboard use and
this open-and-Back path in the shipped scripts, and `make e2e` runs it against
the built backend over a real store with a 17 MiB file.

The editor mounts at most 1,000 lines. A row above and below them reaches the
previous and next 1,000 lines, and **Go to line** (Ctrl+G, or **More**) takes a
line and column. Going to a line of the page on screen gives up any other page
an earlier Find or Go to line is still reading: when it arrives it is kept, and
the editor stays put. Line numbers that lead to the original source, or to a
module's bytes, are one Tab stop: Up/Down, Page Up/Page Down and Home/End move
between those of the mounted lines, and Enter follows one. The target line retains at most 16,384 UTF-16 units (one
additional unit may preserve a surrogate pair); other lines retain at most 512
each. Omitted-column markers sit outside source text. Find and original-byte
links reveal an excerpt containing the requested absolute location, rather than
increasing these limits. The code scrolls sideways only when that location is
out of view, so a match in view keeps its line numbers. Colors resume from lexer checkpoints saved every 4 Ki
UTF-16 units of the document, so later windows and clipped columns color exactly
as a pass from the start would. Checkpoints extend in steps of 64 Ki units
between tasks; a window they have not reached shows **coloring…** in plain text
until they do, and its mounted rows are then colored in place rather than
rebuilt. Captured bytes, line endings, BOMs and absolute runtime locations
stay unchanged. The current document has one sparse line anchor per 128 lines,
within a defensive 64 Mi UTF-16-unit inspection limit.
Derived/Pretty mappings are projected only for mounted lines.

Investigation history retains logical line/column windows with the exact source
and representation owner, then restores pane scroll. A changed derived-analysis
version or intrinsic assumption cannot restore a stale representation window.
Ordinary evidence refresh leaves Find and the current window in place; explicit
original-source pivots choose their own retained location.

The editor toolbar is one row: the URL, **Open file**, Find (Cmd+F), **Inspect**,
**Graph** and **Readable** for a Wasm module, **Map**, **Debugger** and **More**, which holds
Compare with (for a Wasm module), Go to line,
Rename, Decode range, Facts, Track calls, Static cleanup, **Run offline…** (for
a Wasm module) and Details. The row
never wraps at any width: the URL shortens first (its tooltip keeps it whole),
then Find, and when the commands still do not fit, Debugger, Map, Readable, Graph and
Inspect move in that order to the top of More and return once there is room. Find's coverage
sentence is its tooltip. The status bar shows the
caret line and column, with the original location in a pretty-printed or derived
view (`Line 1204, Column 5 (original 1:48213)`), the selection length, the
evidence state (Original, or **Rewritten** in amber for the static cleanup's text),
the language and layout, the **{ }** toggle, the size and the SHA-256. Size and
digest belong to the text on screen: rewritten text shows its own, as `rewritten
sha256`, with the captured digest in the tooltip, and a row above the code says
it is not the captured code. The position is never cut and its tooltip is the full text.
When the bar is too narrow it drops whole items instead of squeezing them: the
hash, then the toggle's label (leaving **{ }**), the language, the size, a
selection's raw offsets, the evidence state, the selection length and a
selection's raw range. **Rewritten** is never dropped. Dropped parts of the position stay in its tooltip.
`tools/check-sources-controls.mjs` checks what the state, size and digest
describe, **Show original**, **Open file** and where focus goes, in a DOM model.

The Sources sidebar starts closed. Details opens source metadata, JavaScript
facts and static cleanup; it remains available at narrow window sizes.
Wasm modules and native guest bytecode buffers open as an inert hex view of
their retained bytes (offset, hex and printable columns, labeled **WebAssembly
hex** or **Guest bytecode hex**); bytecode is never decoded as text. Guest
adapter recipes are JSON text.

VM analysis is a secondary Traffic view, reached through Related VM candidates
for a selected native request with a complete root identity. Incomplete native
rows stay in Traffic with an unlinked notice; they never
silently open session-wide analysis. The request-scoped view uses only acknowledged response
creator chains; its arrow button goes back to where it was opened from. Use workspace navigation
explicitly to inspect unfiltered session analysis.

When the selected finding has a validated opcode workspace, VM Lab adds the
handler mapping, runtime typed-array bytecode preview, characterized coverage,
named omissions, and residual unknowns beneath the unchanged detection detail.
Handler rows keep inferred candidates visible even when the runtime sampler is
unavailable, and support Up, Down, Home, and End selection. With no runtime
samples, the Coverage diagnostic says that none were kept and what to do with
the browser at hand: start a session with Wasm dispatch sampling on, or arm the
script's sites with the file under **Native probe sites**, or that no site of
the script can be sampled. Static dispatch, Canvas calls and snapshots still do
not prove a guest PC.
The **Dispatch sites** panel shows each site's structural
[dispatch classification](../../protocol/vm-dispatch-classification-v1.md) as
`kind / selector source / repeats` text on dispatch-inventory and handler-table
rows, and lists every classified site, including JavaScript workspaces. A
one-shot router reads `router, no guest opcodes claimed`. Element handler
tables list each segment's evaluated slot placement.
The **Runtime claims** panel lists
[observed claims](../../protocol/vm-opcode-workspace-v2.md#observed-claims-and-nested-guests)
from retained native rows beside, never inside, the handler list. Each claim
shows its stream, site, selector, opcode, handler and supporting events, and
whether the static claim agrees, disagrees, was withheld or is absent; a
disagreement keeps both statements under an amber rule. A `call_indirect` claim
names the slot and callee function and compares them with the element
segments' entry for that slot; a table filled at run time is withheld. WebAssembly workspaces
also list nested guests: an inner interpreter, its buffer and opcodes, and the
outer site and handler that drove it, named exactly by the capture or inferred
from sequence order. The viewer recomputes every claim and
link from the retained rows and rejects a document that does not match.
Parse failures and binding refusals remain counted, visible text in the
Dispatch sites panel. Worker execution failures return a retryable API error and
are never persisted or cached as an analysis. Workspace failures retain the last
valid workspace and never remove detection findings.

Traffic is grouped by browser tab with an All tabs scope and a domain
selector. Each chip is named by its tab's newest main-frame page (the index's
`page` for each tab): its host, or, where tabs share a host, the page's last
path segment, then its whole path, then the tab ID beside it. A navigation that
leaves its tab on the page it was on does not name the tab: a download, an
answer without a page (204 or 205), or one stopped before any answer. A page
type saved only for its `Content-Disposition` still names it, because the index
does not read header artifacts. A worker
request linked to several tabs (`request_tabs.js`, from `tab_set` and
`request_tab_link`) appears in each with a marker such as "Service worker · 2
tabs", or "Service worker · installed from 1 tab" for a version that has had
no client yet; All tabs counts it once. The footer also names counted
service-worker requests no page caused and browser prefetches with no page. Extension traffic, recorded when
**Extension traffic** is on in **Advanced options** (`request_extension_link`), has one
"Extension <id>" chip per extension. The request index joins the same links, so
chips, the tab filter and the footer count cover the whole session. There is no
Unattributed group: a row without an owner is a capture error, counted in the
footer, whose button lists those rows.
See [request owners and tabs](../../protocol/native-network-v3.md#request-owners-and-tabs).
Evidence retains the original payload and trace actions, which sit beside the
rows in a detail pane at least 760 px wide and below them in a narrower one. The
**Evidence** button above the tabs shows it, and pressed again goes back to the
tab before it. General, Initiator and Timing display only recorded observations.

## Deobfuscation engines

Deobfuscation stays inside **Sources**. Select a JavaScript source and use the
**Static cleanup** control to switch between original evidence and the mapped derived view.
Open **Details > Static cleanup** to inspect the report. Cleanup preserves the
current sidebar visibility so narrow-screen overlays do not hide the code. It
uses REB's existing local Rust/Oxc worker;
it does not call or embed an online deobfuscation service. No input is executed
or uploaded to a third-party service. **Compare original / cleaned** shows
both inert texts, at most 8,192 UTF-16 units of each, starting shortly before the
first change; each says where its preview starts and how much it leaves out, and
never splits a surrogate pair. Full-source SHA-256 values identify the
original and cleaned UTF-8 text; the cleaned hash is computed locally after
source-map admission and is not an equivalence proof. The existing changed-span
inspector retains exact original/derived ranges beyond those previews.
**Previous change** and **Next change** move the code to that change, in the
cleaned or the captured text, whichever is shown, and keep the focus in the
report.
**Original**, and **Show original** on the **{ }** toggle, return the editor to
the captured text. **Discard cleaned result**
removes the current option's cached derivation, retires a pending retry and
returns to original text; late responses cannot restore it. Another analysis
requires explicit retry. Neither action edits or deletes the original artifact.
Unsupported behavior remains visibly unresolved even if no resource budget was
reached; no safe rewrites is not a claim that source is unobfuscated. This is a
separate ephemeral derived view, not a persisted replacement capture.

The status-bar **{ }** toggle pretty prints JavaScript, JSON, CSS, and HTML using
the detected source type. JavaScript, CSS and JSON with a line over 16 KiB open
pretty-printed, shown as **Pretty-printed · Show original**; the choice either
way is remembered per artifact for the session. **Show original** always shows
the captured text: over a cleaned result it ends the cleanup as well as the layout. Both ways, and turning static
cleanup on or off, keep the reader's place: the line that holds the same code
is shown at the same height. The place is the caret while it is in view, else
the line last moved to, else the first text in view; on another page of the
layout it is shown once that page is read. The gutter numbers formatted
lines; its tooltip names the original line and column. A complete JavaScript artifact is laid out by the
backend's Oxc formatter (`get_source_format`, [Source format v2](../../protocol/source-format-v2.md)):
Prettier's layout at 80 columns, with every token printed as captured. Sources
reads it one 1,000-line page at a time; each page's anchor names its first
original offset, so the editor maps every character back by walking that
page against its slice of the evidence, and clicking a formatted token shows
the exact raw range it came from. Each page's colors continue the original's
lexer state where it starts. The page shown stays while the next is read, and
Find searches the complete evidence text and opens the page that shows each
match. While the first page is read the original stays on screen. If
the source does not parse, the backend is unavailable, or the text is derived,
lossy or another language, the in-page formatter is used: the status bar
names the whitespace layout and the row above the code says why. It runs in a Web Worker (on the page, after one task, where
workers are unavailable). It can format either the original evidence or the
active deobfuscated representation, so an unchanged deobfuscation result does
not leave a minified bundle on one line. Pretty printing changes only display
whitespace, keeps source-line mappings back to the captured bytes, and never
rewrites stored evidence. Both layouts map back through one sync point per
4 Ki formatted units rather than a segment per change. The in-page formatter
streams its tokens over text of any size.
**Details > Static cleanup** shows analysis, assumptions, omissions, and retry actions. The native app ships a Rust/Oxc worker for static AST rewriting
over captured artifacts of any size. It needs no Python runtime. Building the app
requires a current stable Rust toolchain (`rustup toolchain install stable`).
The Rust backend preserves classification, formatting, and literal-table
analysis for captured artifacts. The Deobfuscation details
name the engine. Dynamic decoding remains unimplemented and is reported as an omission. Static table substitution is
restricted to non-escaping local tables with proven own-index reads.

Failed analysis remains visible until **Retry analysis** is selected. A failed
retry retains the last successful result. Source selection does not switch the
Sources editor away from original evidence. The whole artifact is analyzed and
every change, table and segment of the report is admitted. Analysis has no
deadline: the report shows the elapsed seconds while it runs, and **Cancel
analysis** stops the backend worker and retires the request, so a late response
cannot replace the report. The UI keeps the newest analysis whatever its size,
and up to seven earlier ones while all fit in 64 Mi UTF-16 units of text; an
evicted one is analyzed again on request, from the backend's cache of recent
results by source SHA-256. The cache distinguishes source hashes and artifact
identities. The report retains the last successful summary and snippets during
a retry or failure. Cancellation and errors require an explicit retry.

The report's changed-span inspector shows one validated replacement at a time,
with Previous/Next, exact half-open UTF-8 ranges, and original/derived snippets
limited to 2,048 UTF-16 units each. Snippets scroll independently; truncation is
visible and never splits a surrogate pair. In the HTTP live workspace or browser
development UI, and in the stored-evidence window, **Reveal original range**
verifies captured original bytes through the existing Facts path. It never
executes source. Pretty printing remains a separate display layer.

Transformation families, heuristic classification signals, recovered table
summaries, and assumptions have explicit counts and four-row paging.
Generic omissions do not hide recovered tables. Raw table entries are not shown;
only admitted summary fields and each table's 512-character decoded preview are displayed. Family totals
are whole-report metadata, not invented explanations for a selected replacement.
Classification is labelled as a heuristic, not a probability or equivalence proof.
Missing legacy change metadata is shown as unavailable; code-point maps do not
offer exact UTF-8 change inspection. Small selection/page/disclosure metadata
lives with its bounded cached analysis and disappears on eviction. History does
not restore intrinsic options or the selected change.
The [versioned contract](../../protocol/deobfuscation-v1.md) defines source-map
units and how native replacements map back to their original expressions.

The production Rust AST passes and their ReverseJS comparison are documented in
[method coverage](../../docs/product/deobfuscation-method-coverage.md). The browser
server uses a built worker when available (debug before release), or the explicit
`REB_DEOBFUSCATOR_WORKER` executable. Worker failures remain errors; a missing
worker makes AST operations unavailable with an explicit error. Deob stays inside Sources.

## Track calls to a function

To follow calls of a page function such as `window.hsw`, open its captured
script in **Sources** and either type the name in the
**Track function calls** pane of **Details** and press Return, or put the
cursor in the function (click it, or use **Go to line**) and
choose **Track calls** in **More**. The position must be in the original
view, not a pretty-printed, derived or Wasm view. The backend resolves the
exact artifact and saves one site; it never guesses. A name bound by several
definitions, or by none, lists the candidates with their line, column and a
context line: **Show** reveals one and **Track this one** saves it. A
bare-parameter or `async` arrow, a generator, a class constructor or a class
initializer is refused with its reason, as is top-level code. Context lines
and labels are captured text, inserted as text.

Saving changes nothing in the open page. A capture the app started follows the
saved set: the pane says it tracks a saved function at once, and a removed one
stops recording new calls while a call already running still settles. A
function the page compiled before it was saved is tracked after the page
reloads. A function saved once the capture has used all of its site slots
waits for the next capture, and the pane says so. That is 48,806,446 sites,
the most one shared memory region carries to a renderer. With a Brave built before site
revisions the pane says tracking starts with the next capture. The start panel
that **New Live Session…** opens shows "Tracking N functions" with each label
and script URL, a Remove for each and Clear All (which asks once more), and
the capture it starts arms a private copy of the set, which its backend
rewrites as a slot table when the set changes. The native app reads and
rewrites the saved file for the panel; a Remove names the list the panel
showed, so a list that changed since is refused rather than edited. Content mode also records
the calls' settled-value digests; Metadata mode does not. The titlebar names
what the running capture tracks, says when its Brave predates invocation
capture and started without the sites, and warns when this session retained
another version of a saved script, which the saved site will not match. The
saved functions, any number up to the 48,806,446 one capture can arm, are in
`~/Library/Application Support/Origin Trace/js-invocation-sites-v1.json` with a
label sidecar; `REB_JS_INVOCATION_SITE_STORE` names another file. Stored-evidence
native mode has no backend for these routes and says so. The routes and
matching rules are in the
[HTTP API](../../protocol/http-api.md#saved-javascript-invocation-sites).

## Captured JavaScript facts

In **Sources**, select a captured JavaScript artifact and choose **Facts**.
The existing Rust/Oxc worker analyzes the whole artifact, whatever its size, and
returns every lexical scope, declaration, callable, region and operation for
that exact session, artifact and SHA-256. This is an explicit, inert analysis
action. Derived text is not accepted. While it runs the status shows the elapsed
seconds, and **Cancel** stops the worker; there is no deadline. A 9 MB bundle
analyzes in about two seconds, and analyzing the same bytes again reuses the
backend's report. The Details pane shows complete-within-profile, partial and
unavailable states, diagnostics and unknown-effect frontiers. The category menu
counts each table, and each category reads 100 rows per page from the backend.
In **Bindings**, search declaration names and choose **Find lexical
operations** to inspect exact-ID references, reads, writes, calls and constructs;
the backend answers both, so a report of a million rows is never sent to the
page. Same-name declarations in different scopes remain distinct; operation rows
can return to their declaration explorer, and **Back** returns to the list it
came from. Ambiguous targets offer an explicit candidate chooser listing every
duplicate declaration and remain candidate links. Unresolved/dynamic names and
property targets never become binding links. Counts describe static operations,
which can share one source occurrence, not runtime uses or dataflow. Call
targets remain unknown. This panel always analyzes the whole selected artifact;
the API's `region_start_byte`/`region_end_byte` scope is not exposed here.
**Reveal declaration** and operation **Original bytes** actions use the same
verified UTF-8 reader. Changing the explorer selection cancels its pending
reveal. Source identity changes and successful reanalysis clear selected fact
IDs; a failed retry preserves the existing report and selection. Search supports
Unicode composition and keeps captured labels inert. Nothing executes source,
adds capture, or persists an index. Shadowed declarations retain distinct IDs and ambiguous bindings
remain candidates. Neither is proof of initialized values, dataflow or runtime
call targets; region-local order is conditional on entry and normal completion.

An **Original bytes** link loads the complete original artifact in one
request to the content route, checks its SHA-256,
and strictly decodes UTF-8 while retaining a byte-order mark. It then switches
the existing editor to original source and reveals the selected half-open byte
range. The start-line span is highlighted when browser highlights are available;
multiline ranges remain explicitly labeled. Links beyond line 20,000 now mount
the corresponding bounded line/column excerpt; a clipped highlight is labeled. A lossy preview,
a different session, changed hash or derived representation is never used as a
byte-coordinate substitute.

Cancel, closing Facts, source changes and leaving Sources discard pending
responses, and a request that goes away stops its worker. A newer page retires
the older page read, and a cancelled page leaves the view on the rows it shows.
Response readers copy each body into one buffer that grows with it; an
original-source chunk must be exactly its declared length. They yield every 256
chunks so fragmented responses cannot starve cancellation, and cancelling does
not wait for producer cleanup. Retries are explicit, and a failed retry
preserves the last successful report for the same exact source. Each open
source keeps its report summary, its page and the view it answers, so another
tab and back shows them again without a read; closing the source drops them. One
verified original source is retained.

The native app's live workspace loads the bundled Rust HTTP backend and shares
this feature with browser development. The `reb://` stored-evidence window
forwards both Facts routes to the backend it runs over the same stores, so it
has the same feature; no Swift parser or duplicate validator is substituted.
See [JavaScript source facts v2](../../protocol/javascript-source-facts-v2.md).

## Programmatic HTTP access

The Rust backend's endpoints are described in the
[OpenAPI 3.1 specification](../../protocol/openapi.json). Run
`apps/origin-trace-backend/target/debug/reb-api list` from the repository root to discover
CLI operations. The `call` command requires an explicit loopback URL or the
server's `--endpoint-file`; see the [HTTP API guide](../../protocol/http-api.md)
for examples, locality checks, and known gaps. The CLI does not start or control
an installed native app session, and the native custom-scheme interface is not
itself an HTTP server.

## Readable function view

**Readable** on a captured WASM artifact shows one function as folded
expressions above the linear disassembly and hex, in the split Graph uses;
opening Graph, Map or Compare closes it. The Inspect notice, the identification
summary and the Trace value panel step aside while it is open, so the function
keeps about two thirds of the height; a trace returns with Inspect. Each line shows its first byte offset, and its
tooltip lists every byte range it covers. Choosing a line, or Enter on the
selected one, reveals that byte in the linear view. Arrow keys, Page Up and
Page Down, Home and End move the selection, and moving past either end of the
400-line window reads the neighbouring window; **Earlier lines** and **Later
lines** do the same. A line the lift did not fold keeps its disassembly text
and a **raw** chip, and the header counts lines, instructions, raw lines and
temporaries. The function index field and the previous and next controls
choose the function; [which one it opens on](#basic-block-graphs) is shared
with Graph and said beside the title. A researcher's name for the function shows beside the title, from
the same names as Inspect and Graph; the listing keeps the module's names.
Lifted text and names are inserted as text. The contract is
[WASM pseudocode](../../protocol/wasm-pseudocode-v1.md).

## Module comparison

**Compare with…** in **More**, shown for a captured WebAssembly module,
replaces the code view with a function match table between this module (A)
and another captured module (B) chosen in the header, read from
[`/api/wasm/diff`](../../protocol/wasm-module-diff-v1.md). B starts as the
module whose URL is most like A's, skipping a re-capture with A's own bytes;
choosing another module drops any slower read still running, so a late answer
never lands over the chosen pair. The summary counts
every status; the filter chips (All, Changed, Added, Removed, Ambiguous,
Unchanged, and Unclassified when a limit stopped matching) narrow the rows,
and **Show more rows** reads the next page of 200. A newly chosen module or
filter starts the table at the top; Show more keeps the place. Rows scrolled
into view, by a click target or by Tab, stop below the sticky header. Each row shows its status,
each side's function as `name · func N` (the index alone when unnamed), the
method and the score. Each member of a tie is its own ambiguous row, and its
empty side names the tie and how many functions of the other module are in it
(`tie 1 · 2 in B`); no pair is chosen. Selecting a function opens **Graph** on that function in its own module,
with the hex pane beside it at the function's first byte, and records the step, so Back returns. Imports have no body and are not
links. Omissions from a partial comparison are listed above the table,
including that its pages can repeat or skip rows (Show more says so too), and
a partial table is never kept, so reopening or choosing the pair again
compares again. An error keeps **Retry comparison**; omissions of an earlier pair are cleared
first. Graph, Map and Inspect close the table, and Escape or **Close** returns
focus to **More**. Reopening it on either module of the last pair selects the
other. The stored window (`reb://`) reads the same route from its bundled backend. Captured
names are inserted as text, with the researcher's names for modules and functions
beside them. The Inspect notice and the identification summary step aside for the
table. `wasm_diff_view.js` and `wasm_diff_view.css` own the view.

**Carry annotations…** copies names and comments between the two modules over
the matched functions. It first runs `carry_wasm_annotations` as a dry run and
shows what would be copied, what is left behind and why, with the functions
listed; **Swap direction** previews the other way. Nothing is written until
**Copy** is pressed, and an entry the receiving module already has is never
replaced. A lost answer says so and offers **Preview again**. It trusts the
default match methods only: call-graph and structure matches are reported as
left behind. `wasm_carry.js` owns it.

## Basic-block graphs

**Graph** on a captured WASM artifact draws one function at a time as basic
blocks, above the linear disassembly and hex. The graph takes about two thirds
of the height; drag the divider between them like the other pane splits, or
use **Linear** to hide the linear pane (hidden at first in a window under 600
px high). Neither pane keeps a control or a scrolled row under the divider
(see [Pane sizes](#pane-sizes)). The text view's line window and search
notice are hidden while Graph is active.

Graph and Readable open on the function that holds the byte selected in the hex
or Inspect rows (a click, a selection, Find or Go to line), with its block or
line selected and its row kept in view. While no other byte is selected they
keep to the function shown last, in either view, and in a module that was only
opened they take the largest. The heading says which it was, `holds byte 0x95`,
`shown last in Graph` or `largest function`, until another function is chosen
(`createWasmFunctionChoice` in `block_graph.js`).

A graph opens at actual size with the
entry block and the successors on its first screen centered in the part of the
stage the minimap leaves clear (the entry alone when they are wider, the whole
graph when it fits), and **Fit** or `0` shows all of it in the part the
minimap and the status line leave clear, the overview cue included when the
fit is below row zoom. The minimap is smaller on a stage under 600 px wide or
280 px high, whatever the window's size, and its outline of the view never
shrinks below about 8 px, so one screen of a long function is still marked.
Zoom goes out as far as Fit needs, at any size. A drag, a scroll, Shift+Arrow,
a minimap click, a zoom or a resized pane stops where half the stage on each
axis still shows the drawing, or all of a drawing smaller than that, so any
edge of the graph pans as far as the middle and the stage never goes blank. Edges
are added to the drawing only where they cross the view, so a long dashed
edge costs its visible length, and each dash keeps its place along the whole
edge as the view pans. Below the zoom where
rows are readable, cards keep a screen-size label and an overview cue says
rows are hidden; further out, cards are filled boxes drawn one path per kind,
so a graph of any size stays a few fills, and the selection and the shown Find
match keep a ring of ten pixels. The zoom controls and the cue are shown only
over a drawing. The footer is one line: the limits, then the key for the edge
kinds this graph has, which folds behind **Key** in a narrow pane. Selecting
a block with the pointer or Enter scrolls the disassembly or hex to its
offset. **Graph** in Static bytecode draws the same view for a decoded image.
Declared flow and an imported **Observed path** are separate layers, never one
graph: the observed layer's cards are retained steps, and a sequence gap is a
card with no edge on either side.

The header gives the name, block count, instruction count and `declared` (or
`observed`). Each block shows its first byte offset as `loc_<hex>`, an
instruction-count badge and rows of offset, mnemonic and operands. A run of
identical `block` openers is one row with a count; the badge still counts every
instruction. A block of only `end`, `block`, `loop`, `try`, `try_table`,
`delegate` or `nop` runs nothing: it is drawn as the first row of the block it
falls into, on a tinted band that names what it held (`end ×3, block`), and
the header counts it, as in `120 blocks (60 folded)`. The folded block keeps
its first offset, where branches land, and every row stays in the document.
Edge kind is never color alone: true is solid, false is dashed, table arms are
dotted, exception edges are long-dashed and calls are dotted. A transfer with
no target in the function (a tail call, an exception that may leave it, a
label past the decoded frames) adds no block: it is an exit row at the foot of
its card, under a hairline, such as `→ throw: may escape`, with a short tick
out of the card's right side at that row, and the card is sized to hold it.
Exception edges run from each block that may throw to every handler that may
catch it, named by the clause (`catch 0`, `catch_all`); a call that may throw
says `call: catch 0`. The selection owns the accent color, which no edge kind
uses. A label is a chip beside its stroke where the edge arrives, never over
it: case lists, exception and call labels always, true and false only for the
selected block's edges, since the stroke already says which. The footer keeps the limits on screen: declared
reachability is not observed execution, and a complete drawing is not a proof.
Nothing here sets `cfg.complete`.

Keyboard: arrows move to the nearest block in that direction, `[` and `]` step
in byte order, Home returns to the entry, Enter shows the block in the
disassembly and hex, `+`, `-` and `0` zoom and fit, and Shift+arrows pan.
Alt+Left and Alt+Right pick one of the selected block's edges, which is drawn
with a halo and named in the status line; Alt+Down follows an outgoing edge to
its target and Alt+Up an incoming one to its source, and the edge followed
stays picked, so the opposite key returns. A click on an edge, or its chip,
goes to its far end: the target when the click was nearer the source, else the
source. An exit row is picked like an edge, and goes to the block it names
when it names one.

**Find** (Cmd+F) searches the drawn function's rows while Graph is open, as a
case-insensitive, single-line literal. Matched blocks are outlined, matched
rows banded and each match boxed, in the overview and the minimap too. Typing
shows the first matched block at or after the selection; Enter and
Shift+Enter step through the matched blocks and wrap. The status line and the
graph say `3 of 14 blocks · 52 rows match`. A Find typed before a function is
drawn runs when it is.

Unreached code never changes how reachable code is drawn: dominators come from
the blocks the declared entries reach. Each set of connected unreached blocks
is drawn below the reachable graph, and an edge from it into reachable code is
an exit row of its card that names the block it reaches (`→ loc_1a2`). A set
with several entries, such as a dead switch whose unchosen arms have no
predecessor, nests as its text does: each later entry hangs under the set's
last block before it, so the joins its arms share stay inside the switch
instead of the whole set laying out flat.

The layout runs in a Web Worker, and the region layout in
`block_graph_layout.js` is always what is drawn first, at any size. When the
backend serves `POST /api/graph-layout` ([HTTP
API](../../protocol/http-api.md#graph-layout)), the header offers **Lay out
with Triskel** for any drawn graph of two or more blocks.
[Triskel](https://github.com/triskellib/triskel) is a CFG layout engine built
on single-entry single-exit regions, vendored in the backend and run in a
separate worker process with no size limit or deadline: on structured control
flow it takes about 10 s at 8,000 blocks and a minute at 16,000. The worker
sends it only the graph's edges and the drawn cards' sizes. The region layout
stays drawn while it runs, the header counts its seconds, and the button
becomes **Cancel**. Its answer is drawn whatever its size, with how it compares
(`Triskel layout · 2.4× as wide, 0.8× as tall`); both drawings are kept, each
at the view it was left at, and the button switches between them (**Show
region layout**, **Show Triskel layout**). A stopped run says `Triskel
stopped`, and a failure says `Triskel failed` with its reason on hover; both
can be run again. Both layout workers reach the route through
`graph_layout_client.js`, which checks each answer's shape and gives each graph
it does not lay out a reason code that each view words for itself; the block
graph asks it to keep any well-formed drawing (`keep`). It sets no timeout:
the caller's signal stops a request, and the backend then stops its worker.
Triskel's and fmt's licence texts ship as
`Contents/Resources/GraphLayoutLicenses.txt`.

The region layout uses dominator regions: each subtree is entered once, so it
lays out alone and only its members' sizes reach its parent. A layer of one
continues the spine. When one member of a layer holds four times the blocks of
the rest, as the rest of a switch ladder or an else-if chain outweighs its
case, it continues the spine and the rest sit beside it, so a chain of any
length stays one column. A wider layer becomes side-by-side boxes, ordered by
where their edges come from so few cross, and wraps into a grid past six; a
`br_table`'s arms are ordered by case. Arms with no way out stack on the spine. Edges leaving a
box share a bottom port, and every back edge to a loop shares one rail. Rails
reuse columns, but a rail inside another's rows always takes a column inside
it, so nested rails never cross; two that only overlap cross once, whichever
way they sit. The dominator tree is computed with Semi-NCA in close to linear
time, so even a function of 100,000 blocks lays out in about a second.

A failure says why. Retry is offered only when trying again can help: the
evidence service unreachable or busy, or the layout worker stopped. A refused
read, an invalid document, or a graph past the memory the layout could
allocate says so without it.

Memory: one function is decoded on demand, layout runs in one worker per view
that stays between jobs and is terminated when a job is replaced or the view
closes, and laid-out graphs stay in a
16 MiB least-recently-used cache that is cleared when the view closes, the
artifact changes or the screen leaves. The canvas is one bounded backing store
that does not grow with graph size, and only visible cards and edges are drawn.

## Trace value

In **Inspect**, select an instruction row (click it or Tab to its offset) and
use the **Trace value** panel under the listing: pick **Whole instruction** or
one operand, a direction, whether to follow **Decisions** (control dependence)
and whether to enter **Calls**, then **Trace value**. Instructions with a fixed
stack effect (loads, stores, arithmetic, `select`, `local.set`) list their
operands as soon as the row is chosen; calls and branches list theirs after
the first trace, from its `operand_count`, every one. The panel reads one
[`wasm-value-flow-v2`](../../protocol/wasm-value-flow-v2.md) slice from
`/api/wasm/value-flow`, complete and paged, with no
node or depth cap and no deadline: while it runs the status counts elapsed
seconds and **Trace value** becomes **Cancel**, which stops the request and
its backend analysis. A superseded read is aborted, and the last slice stays
when a read fails or is cancelled.

The panel is a tree rooted at the seed. **Comes from** groups every source by
kind with its exact count (and how many are an address, a possible value
through memory, or a decision rather than the value), **Goes to** groups every
sink the same way, and **Callers** lists the function's direct call sites from
`/api/wasm/call-sites`. Sections with at most 200 ends open on their own;
larger groups open on request and read their rows a page at a time as they
scroll into view, so a slice of a million nodes draws the same window of rows
as one of ten. The caret on an end row opens its path to the seed: each step
names how the value reached the row above (the operand, the join and the
branch that carried the value into it, the forwarded store, the memory cell,
the call it crossed and the argument it returned through, the decision it
depended on), the locals it passed through, and the node, with a join's
incoming branches beside it. Rows show offset, role and class, kind (with the
import name, local, global, callee or declaration, and the function when it is
another) and the instruction as inert text. Arrow keys, Home and End move
through the tree, drawn or not; Left and Right fold and open a row; Enter or a
click asks the backend for the Inspect row at that offset, in this function or
a callee, moves to its page and focuses its gutter. The slice's mounted rows
carry `data-value-flow` (seed, source, sink or step), reapplied as the listing
remounts. What the slice could not follow is listed in full in a details row
under the status. **×** clears the trace; Hex or another module hides the
panel and drops it. While the block graph is open the panel and its marks are
hidden, since the graph owns that pane, and closing the graph brings the same
trace back. Graph blocks are not a seed.

Each row keeps the identifying part of its kind first (the import name, the
local or the join kind), so it stays readable at the minimum window. The
panel's controls stay on one row at every width: in a narrow panel the field
names, then the check labels, then the title give way, and the controls keep
their accessible names. Before a trace the panel is as tall as its header;
with one it takes up to 45% of the split, and the divider between the listing
and the panel (`pane_layout.js`, `value-flow`) resizes that share, as the
graph's does. Beside the identification summary and its Details at the
minimum window, the listing keeps six rows when there is room and otherwise
what is left above the panel's header, down to two; with less room the Inspect
area scrolls. `tools/check-value-flow-ui.mjs` checks the panel in a DOM model.

## Flow workspace

**Flow** (⌘5, formerly Backtraces) is one screen with four linked panes that
share one selection. Each pane keeps its own zoom and scroll, and changing
pane, tab or layout never changes the selection.

- **Graph** (gold): the session [flow graph](#flow-graph).
- **CFG** (iris): one Wasm function's basic blocks, read and drawn exactly as
  Sources does ([basic-block graphs](#basic-block-graphs)), with the block that
  holds the selected byte offset marked. It opens when a Wasm card is selected
  or followed, or a timeline sample is picked, and names the function from the
  module's name section. Empty, it says how to fill it. **Sources** opens the
  module in Sources at the function's first byte (its body's start), revealed
  the way the entropy map reveals a byte once the module's bytes are held; a
  byte past the end of the module says so in the status bar. The function's
  blocks are read only while the CFG pane is shown. A card picked in the graph
  waits 150 ms first, so moving across cards reads only the card it stops on;
  a function already loading is not read twice, and the last four functions
  read or failed stay, so returning to one needs no read. A session change
  cancels a read or layout in flight and forgets the decoded graphs and
  names, so nothing from another session is drawn.
- **Lineage** (rose): the selected request's recorded predecessors from
  `/api/origin-trace`, what Steps used to show, with the event under
  **Details**. Each link shows how sure it is by line style (solid observed,
  dashed shared identifiers, dotted time-adjacent, a cut for a gap) and what it
  is by colour. A picked sample's selector counts appear under **Selected**.
- **Timeline** (pine): tracked calls in record order (below).

Traffic's **Trace origin** and Evidence's **Show in Flow** open Flow with that
request selected and Lineage showing.

### Moving around

The keys never act while typing in a field, never with ⌘, Ctrl or Option (the
app's own shortcuts), and never take a key the graph or block graph canvas
already handles while it has focus.
- 1 to 4: Graph, CFG, Lineage, Timeline. In the split they move keyboard focus
  to that pane, showing it if it was hidden; in focus mode and in a narrow
  window they switch panes.
- Z: open the active pane on its own, or return to the split exactly as it
  was, with the same panes and sizes. Each pane's corner button and a
  double-click on its head do the same. Returning, focus stays on the pane
  focus mode showed when the split shows it; otherwise it goes to the pane
  focused before focus mode, else the graph, never to the page.
- ⇧C, ⇧L, ⇧T: show or hide CFG, Lineage and Timeline in the split. A CFG hidden
  this way stays hidden when a function is picked; Enter still opens it.
- Enter: follow the selection into the pane that explains it. A sample or a
  Wasm function opens the CFG at its block; a request opens Lineage.
- ⌫ and ⇧⌫, or the arrows beside the title: walk the trail back and forward,
  including jumps between panes. On the graph canvas ⌫ keeps the graph's own
  Back and ⇧⌫ still walks the trail forward. An entry restores the request the
  app showed then, whether or not it was in the trail; when it had none, or its
  request is no longer listed, the app keeps the request it shows (a notice
  says so) and that is not a pick, so Forward stays until another request is
  selected.
- J and K: in the CFG, the previous or next sample at the selected site; in the
  timeline, samples in record order. Arrows move along and between tracks.

The **trail** in the head reads request › tracked call › function › site ›
sample, and each crumb jumps to its item in its pane. A pick keeps only the
crumbs that are recorded relationships of what was picked: a sample keeps its
call, function and site; a call keeps itself; a request chip makes its request
the request crumb and keeps the call it was issued in; a card keeps its
function and row. The app's request stays in front of a pick only when it was
started inside the picked call or its recorded stack walks the picked card;
otherwise the trail starts at the pick, and Lineage and the **Request** list
still show the request. A lineage step starts the trail at that request again;
one that lights a card or selects a call replaces the crumbs under it, and any
other step leaves them alone. When the app selects another request the trail
restarts at it, and the same request renamed is not a pick. A crumb is whole
while the head has room.

In focus mode a tab bar names what each pane holds, and the **Related** rail
lists what links to the selection: the lineage links of the trail's request,
the pick's samples, the function's sampled sites and, when the trail holds it,
the graph card with its row, callers, callees and request where the graph
reports them.
Every entry is listed and jumps; a long section scrolls in place. While it
relates nothing, the rail folds away and the focused pane takes its width.
The rail is rebuilt only when what it lists changes, so an evidence poll
leaves keyboard focus where it is.

### Layout

Container queries on the Flow screen decide the layout from the screen's own
width, so a docked Console or agent narrows it as a smaller window would.
- 1240 px and wider: every pane, with the timeline docked under them. While
  the timeline has nothing to draw (no session, its first read, or no tracked
  call), the dock is its head row, with **Open**; it opens by itself once it
  has calls.
- 900 to 1240 px: CFG is a tab beside Lineage and Details, and the timeline is
  a strip that opens with **Open**, 4, or a jump to a sample. When both do not
  fit, opening the CFG folds the timeline back to its strip.
- Narrower, down to the 760 by 560 window minimum: one pane at a time behind
  the Graph, CFG, Lineage and Timeline switch. Flow opens on Lineage when a
  request was selected before it, else on the Graph.

Dividers resize CFG, Lineage and the timeline: drag, or the arrow keys (Shift
for 50 px), and Home or a double-click resets. Sizes and pane toggles are
remembered per evidence session, at most 16, in the local
`origin-trace.flow-workspace.v1` preference; a store the shell blocks is
ignored. A CFG that opened for a pick is not a toggle: the next session starts
without it, because nothing is picked there yet.

### Tracked-call timeline

The timeline reads
`GET /api/events?session_id=…&category=vm&type=wasm_dispatch_observation,wasm_indirect_observation,wasm_dispatch_overflow,wasm_indirect_overflow,js_invocation_start,js_invocation_settle,js_invocation_request,gap`
forward from the start of the store, 1,000 records a page, at most 4 pages a
read and 8,000 records held; anything unread is stated, with **Read more**.
It reads again from the start when the session changes and on **Refresh**,
through at least as many records as it holds, so it never undoes **Read
more**. When Flow redraws more than 15 seconds after a complete read, it
continues quietly from where its last page stopped and adds what is new; when
nothing is new it redraws nothing. A partial read waits for **Read more**. A
selection the records still hold stays selected, drawn or not, and keyboard
focus stays on the item it was on.

- One track per invocation, keyed by process and invocation ID, along that
  renderer's `sequence_number` order, never wall-clock time. A run of
  sequence numbers nothing here draws is compressed to a break mark (≈). Its
  tooltip counts the numbers, not records: they can be records of other types
  or numbers that were never stored, and the read cannot tell which.
- A track is named by its invocation (`call #12`); the detail line adds its
  site slot. Saved site labels are not applied: `/api/js-invocation-sites`
  lists what the backend's own launcher armed and names no session, so it
  cannot be tied to the session the timeline reads.
- With the backend's decoded `js_invocation` object, a track has start and
  settle marks, a dotted line while the call is open, a solid span only when
  it settled synchronously (returned or threw without a promise; its samples
  and requests were recorded while it ran), the settle's outcome, value kind
  and length (never content), and the requests started inside it. Without that object, calls are
  grouped from the Wasm records' `js_invocation_id` alone, with no start,
  settle or request marks, and a note says so.
- `br_table` samples are ticks with the selector under each; `call_indirect`
  samples are dots with the table slot under each. A number that would reach its
  neighbor is cut (`42…`); its tooltip and the detail line have it whole. Samples
  outside any tracked call (no call, unknown, not observed) have their own lane.
- The Requests lane holds requests started inside a call and, dashed, those
  started while some call was open; a chip selects that request.
- Bounds: 64 tracks, 512 samples and 128 requests per renderer, and three rows
  of request chips; the rest are counted where they would be drawn. Several
  renderers are one at a time, behind a renderer picker. When another request
  is chosen, the timeline shows the renderer that made it; a note says so when
  the records read hold nothing of that renderer. The picker, the pane
  head and the pane's tab count the calls, samples and requests a renderer
  has, and leave out what it has none of. A selection past a
  bound, such as a sample J or K stepped to, stays selected: the detail line
  ends with why it is not drawn, and the drawn item nearest it in record order
  keeps the timeline's one tab stop.
- Gaps are never silent. A notice under the banner names the shown
  renderer's gaps in the words the gap chip uses (`namedGapSentence` in
  `evidence_models.js`), such as **631 Wasm br_table steps not kept (module
  unknown)** or **Wasm call_indirect steps skipped 4 times (limit per
  function)**; the reason names and their counts are its tooltip. It also counts
  the steps `wasm_dispatch_overflow` and `wasm_indirect_overflow` say were
  skipped (identities, and each window's omitted count added up) and the records
  a full queue dropped. It names
  other renderers that have gaps, which the renderer picker also marks, and
  the page counters `sequence_gaps` and `queue_drops`, which cover the whole
  scanned store range, every session and type. A Gaps lane marks each record
  at its sequence and says how many it draws of those it counts, and the pane
  head ends with `gaps`.
- Sample counts read `sample 3 of 16 read`. When the stream refused or lost
  executions they add `more refused here` (an overflow identity at that
  function and offset) or `not every execution`. A read that adds samples
  redraws the CFG, Lineage and Related too, so every pane counts a site alike.
- States: loading, empty (with how to track calls), a failed read with Retry, a
  failed refresh that keeps the last records under a banner, partial reads,
  and counts of undecoded, malformed and repeated records.

Picking a sample selects its call, marks its block in the CFG and its card in
the graph, and shows its selector histogram in Lineage. A `call_indirect` sample
names its table, slot and callee in all three. Under the CFG, the function a
resolved one entered opens from its name; the call it ran in stays on the trail,
and Back returns to the sample.

### Graph selection

The workspace passes `onSelect` and `onFollow` to `createFlowGraphPanel` and
drives the panel through its `select`, `setMark`, `resize` and
`highlightRequest`. A Wasm card
opens its CFG; a sample marks its function's card; Back and Forward reselect
the card a trail entry named. The graph's setters never report back as a
pick, so nothing loops. A pick made through the workspace uses the setter's
answer: a lineage request step lights that request's stack and, once the
graph has read it, the card it selects for it becomes the selection, in the
same trail entry as the step, and a card, caller or callee in the Related rail is selected in the
graph and followed like a click on it, with its CFG and a trail entry. What
the graph selects for the host, reported with cause `host` or `replay` (a
queued `select` landing, the stack of the request the app shows, a trail
entry reselected), updates the Related rail and the pane head but is not a
pick. A Related pick of a card the graph has not drawn yet is no pick either:
the graph selects it once drawn and a notice says so. Every setter the
workspace calls is silent, so only the researcher's own picks come back: the
graph's and the block graph view's setters, the timeline's `select`, and the
app's Lineage row selection. The app counts its request changes in
`state.requestRevision`; a change the workspace asked for itself, during its
own pick or while restoring a trail entry, is not an app pick.

## Flow graph

The Flow workspace's **Graph** pane draws every recorded stack of the session
as one graph ([flow graph v2](../../protocol/flow-graph-v2.md)): request, navigation,
async scheduling and walked cookie-write stacks, folded so that each distinct
stack and each retained source is read once. It reads the graph page by page
and draws all of it, with no card, edge or stack budget; while the backend
has not folded every record, the status bar says how far it got and the pane
asks again. It is observed evidence only; a
call that never reached a recorded request, navigation, task or cookie write is
not drawn, and the status bar says so. The same view is the Graph pane of the
Flow workspace, through the API under [Workspace API](#workspace-api).

### Reading the graph

Each realm reads top to bottom like a disassembler's CFG, and the realms are
packed side by side, so a large session fills a wide pane rather than one
tall column.
- **Realms:** each realm is a band of its own width, and the bands are packed
  into columns in call order, down a column and then on to the next. A realm
  that calls or posts into another comes before it, so an iframe follows its
  parent; an unrelated out-of-process frame comes after the group it is not
  part of. A call between realms runs along the corridor beside its band.
- **Band label:** each band has a faint tint of its own and names its realm
  in a top corner: the scripts' origin, the realm (execution context), the
  frame its stacks were recorded in and the process. The label takes the
  corner no edge crosses, the right one when both are clear, so it never sits
  on the spine. It stays pinned under the heading while its band is in view,
  at the same size at every zoom, and stops short of the minimap and of a
  Details drawer over the canvas. A pinned label is left out while a card is
  under it, so it never hides a card's name; the band's tint still marks the
  realm.
- **Rows of the graph:** inside a band they are call depth, callers above
  callees. A band entered from another starts at its own top row.
- **Card header:** each card is one function. The header is tinted by the
  card's kind and gives its name, a boxed badge with the number of distinct
  stacks that passed through it, and the kind as a pill (`JS`, `EVAL`, `WASM`,
  `REQUEST`, `NAV`, `COOKIE` or `CHAIN`).
- **Location line:** under the header, the card gives `file:line:column`,
  `VM<id>` for eval code, or `func <index> · module.wasm`.
- **Call rows:** one row per call the function made, in source order, the way
  a block lists its instructions. Each row has:
  - the call site: `line:column`, or `+0x<offset>` in a Wasm module;
  - a mnemonic: `call`, `await`, `postMessage`, `setTimeout`, `rAF`, `request`,
    `navigate` or `cookie`, in its edge's colour;
  - the callee;
  - a note saying what the call crosses: `→ frame.test`, `JS → Wasm`,
    `Wasm → JS`, `into eval` or `via microtask`;
  - how many records walked it.
- **Requests:** a request, navigation or cookie write is a row of each function
  that made it, not a card of its own, unless nothing recorded calls it.
- **Row pages:** a card shows eight rows at a time. A card with more ends in a
  pager row whose halves page back and on; J and K page with the selected
  row, and Details lists every row.
- **Unresolved and cut frames:** an unresolved frame keeps its script ID and
  reason on a dashed card. A card whose earlier async callers were not recorded
  has a dashed stub above it.
- **Recursion:** a recursive call is a small loop on the card's right edge.

### Colour and edges

Colour says what a thing is. Every colour is a custom property in
`flow_graph.css` that aliases an `app.css` token: Rosé Pine Moon in the dark
theme, Dawn and the light app palette in the light one.

| What | Dark | Light |
| --- | --- | --- |
| JavaScript card | foam | Dawn foam tint, pine text |
| Wasm card | iris | Dawn iris tint, code text |
| eval card | gold | Dawn gold tint, amber text |
| Request or navigation card | rose | Dawn rose tint, green text |
| Cookie write card | love | Dawn love tint, red text |
| Chain card | faint, muted text | faint, muted text |
| Call edge and `call` | foam | Dawn foam edge, pine text |
| Await or task edge | gold | amber |
| Crossing edge: a frame change, JavaScript to Wasm or back, a call into eval | love | Dawn love edge, red text |
| Request, navigation or cookie edge | rose | green |
| Frames omitted | faint, dotted | faint, dotted |

- **Hue and ink:** each kind has a hue (`--flow-js` and so on) for its header
  tint, outline, pill and minimap block, and an ink (`--flow-js-ink`) for text
  in that colour. Each edge family has a stroke (`--flow-edge-call`) and a row
  ink (`--flow-ink-call`). Tint strengths are plain numbers
  (`--flow-tint-head` and so on) that the canvas reads as alpha.
- **Contrast:** every ink, and the name, badge and muted text, clears 4.5:1 on
  the card, on its tinted header, on its pill and on a selected or marked row
  in both themes. A hue that would not, such as Moon's pine or Dawn's gold,
  never sets text.
- **Line style:** every edge is observed, so it is solid; only an omitted
  run of frames is dotted. Colour is never the only carrier: a crossing, a task
  kind and a request are written on their rows too.
- **Lit stack:** when a request or a card is selected, the stacks it lights
  glow, with a heavier stroke and a soft shadow of their colour, and their
  cards keep full colour. Cards and edges off them are dimmed: a dimmed card
  keeps its place, its fill fades toward its band, its tint and outline fade,
  and its text turns muted, still at 4.5:1. A match of Find is never dimmed.
  With nothing selected, nothing is dimmed.
- **Selected card:** a 2 px outline, a soft ring and a glow in its kind's
  colour. The selected row has a band and a bar in that colour.

**Routes:**
- Edges leave the caller's bottom and enter the callee's top in orthogonal
  runs with rounded corners, the same shape Triskel's waypoints take. Each edge
  is outlined against the canvas, and its width follows how many records
  walked it.
- A call leaves and enters its cards over its own segment, or over the card
  at its other end, when the order of the card's calls allows, so it runs
  straight without a jog under or over the card.
- A call that skips rows runs down between the cards it passes, straight
  where its neighbours leave room and with a jog where they do not. A back
  edge inside a band runs up the band's right gutter.
- Every horizontal run has a line of its own in its gap, so two edges never
  share a line, touch or merge: where two edges meet, they cross. The lines
  are ordered to avoid crossings, and a gap grows to fit them.
- A call into another band runs along the gap under the caller's row to the
  corridor beside its band, along the corridor, and into the callee along the
  gap above its row. A call that passes a column runs over the columns on the
  highway at the top. Each call between bands has its own corridor and
  highway line.
- No run crosses a card.

**Key** in the status bar explains the edges, the row colours, the kinds, the
card marks, the bands and the limits. It opens inside the pane, over the
graph, in two columns when the pane is 900 px or wider, and takes the
keyboard: the arrows, Page Up and Down, Home and End scroll it when the pane
is short, and Escape closes it and returns to its button.

### Folding, selection and the request journey

**Folded**, the default, folds runs of pass-through frames inside one realm
into a stacked chain card: one call in, one call out, the same count, no
boundary, no recursion. **Every frame** draws them all. The two form one radio
group. Space, Enter or **Expand chain** opens one chain, and **Fold chain** on
a member closes it again.

Selecting a card lights every stack through it and marks the rows those stacks
took.

**Requests:**
- The **Request** list opens on a placeholder. Requests to the same target
  carry what tells them apart: their renderer request ID, or the browser's
  request number for one no renderer made.
- Choosing a request lights only its stack and selects the row that made it.
- The view fits that stack when it fits legibly, else it shows its top at
  reading size.
- The status bar names the request, the function that made it, the realm, and
  the counts of distinct stacks and cards.
- **Request stack** lights the chosen request again after another selection.
- A request with no recorded stack, or that no renderer made, lights nothing,
  and the status bar says so.

A card's and a request's stacks are read when they are selected
(`GET /api/flow-graph/paths`), and the last 256 answers of the graph's
generation are kept, so going back to a card reads nothing.

**Lineage** (V, the toolbar's **Lineage** or **Draw its lineage** in the
menu) draws only the cards the lit stacks walk, left to right, causes left of
what they led to. Each realm is a column as tall as its own cards. The whole
lineage is shown when it fits at a legible zoom; a wider one is shown at
reading size around the selected card, slid to the lineage's start so no side
of the view is empty. Selecting a card inside it keeps it; choosing a request
draws that request's lineage; selecting a card outside it, Escape or
**Lineage** again returns to the session with the selection in view.

**Hover and menu:**
- Hovering a card, a row or an edge shows its facts beside the card: kind,
  location, realm, call sites, distinct stacks, records, and what it crosses.
- Right-click, the context menu key or Shift+F10 opens the menu, with each
  item's key.
- On a row, the menu offers **Follow call** and **Copy call site**.
- On every card it offers **Open in Sources**, **Expand chain** or **Fold
  chain**, **Go to caller**, **Center on card**, **Show details**, **Copy
  name** and **Copy location**.

**Details** (I) opens a side panel with:
- the location, realm, and script ID or Wasm function index;
- the records and distinct stacks;
- every caller and callee, with the boundary and the call sites;
- the requests the function made.

Every list is whole. A list longer than twelve rows scrolls in place and
builds only the rows in view, one line each with its whole text in its
tooltip.

With nothing selected it lists the realms (each jumps to its band), the
crossings, what was not decoded, and what stacks cannot contain.

**Find** matches names, files, hosts and requested hosts. It says `1 of 3`,
steps with Enter, Shift+Enter or its arrows, and never dims a match. It gives up
its width first in a narrow pane, so the toolbar stays one row down to 560 px.

**Status bar and feedback:**
- The heading names the distinct stacks; its tooltip and the Key give the
  functions, sinks, realms and folded chains.
- What this graph is missing (records not read or not readable, edges not
  drawn) has a row of its own over the status bar, whole at every width.
- The status bar names the selection and the evidence: records, the crossings
  by kind, the layout engine and how far the fold got. In a narrow pane the
  record counts and then the engine make room for the selection, whose name
  and location give way before its stack count.
- Copy feedback is a toast, so a refresh-failure warning stays until Retry.
- A refresh keeps the selection, the expanded chains, the mark and the view
  wherever the same functions are still in the graph.
- An empty or failed graph asks again on **Refresh** or **Retry**, when the
  view reopens, or when the app has seen more script-started requests; an
  evidence poll never asks again otherwise, and never restarts a read that is
  still running.

### Keyboard and zoom

**Keyboard:**
- Arrows move to the nearest card.
- J and K step through the selected card's calls.
- Enter follows the chosen call. On the card itself it opens the function in
  Sources or expands a chain; a Wasm card goes to the host's `onFollow` when
  there is one.
- Backspace or Alt+Left goes back.
- U goes to the caller that reached the card most often.
- O opens the function in Sources.
- S copies the chosen call site.
- Space expands or folds a chain.
- Escape clears the selection, then closes Details.
- `/` focuses Find.
- `+`, `-` and `0` zoom and fit, and Shift+arrows pan.
- F centers the selection.
- I toggles Details.
- C and L copy the name and location.
- V draws the lit stacks' lineage alone, or returns to the session.
- M shows or hides the minimap.
- Letters do the same with Shift. Keys with Command, Control or Option are the
  app's, except Option+Left.
- A key the host claims through `hostKeys` is left to it. The Flow workspace
  claims its own chords: ⇧C, ⇧L and ⇧T show or hide its panes, ⇧⌫ walks its
  trail forward, Z toggles focus mode and 1 to 4 switch panes.

The canvas announces this list through `aria-describedby`.

**Zoom:**
- The first view fits the whole graph when its rows stay legible, and shows the
  selected request's stack or the selected card when there is one. A larger
  graph opens at reading size where the most cards fit whole, never as an
  unreadable overview or on an empty part (`flowGraphPlaces` in
  `flow_graph_viewport.js`), with its cards clear of the heading, its toolbar and
  the minimap. A resized pane or a realm laid out again places it anew, until the
  view is moved or something else is selected.
- The view stays on the graph. Every change of view, a drag, a scroll,
  Shift+arrows, a minimap press, a zoom or a resized canvas, keeps to the
  block graph's rule, `graphBoundView` in `block_graph.js`: half the canvas on
  each axis still shows the graph, or all of a graph smaller than that. Fit
  (0) shows all of it at any size. `tools/check-block-graph-ui.mjs` checks the
  rule in a DOM model. A resized canvas keeps the selected card in view when
  it was in view before.
- Rows show from 85% zoom.
- Below that, cards sketch their rows in their rows' colours and paint their
  names at screen size, and band names sit on plates.
- Below 20% they are boxes filled with their kind's colour, and plain calls
  become hairlines.
- Below 4.5% each realm is one block with its name and its card and request
  counts, and the calls between realms are bundled per pair of realms, wider
  for more calls. A bundle to the next realm in its column runs straight down
  between the two; any other follows its heaviest call's route, which keeps
  off every card and on a line of its own. A name sits inside a block wide
  enough for it, else beside the columns. Clicking a block shows its realm.
- The minimap takes the graph's shape: a tall graph gets a tall column (up to
  440 px, or 55% of the canvas) with bands, cards in their kinds' colours,
  edges in theirs and the view box; a wide one a short strip. Its width
  follows the canvas, from 72 to 170 px. It hides while the whole graph is in
  view, in a short canvas, and in a canvas narrower than 820 px unless M shows
  it.
- Centring a card keeps it clear of the minimap and of a Details sheet.
- The tools drop under the heading when the heading's whole text and the
  tools do not fit side by side. In a pane narrower than 760 px Details is a
  drawer over the right of the canvas, at most 300 px wide, and the heading
  and tools keep left of it, the tools wrapping there rather than running
  under it. Counts carry the locale's digit grouping.

### Workspace API

The Flow workspace creates this view as its Graph pane, with the app's `open`
and `available`, and shows or hides it from its own `sync`, which the app
calls with the session, the selected request and the stack count.
`createFlowGraphPanel` takes, besides `host`, `open` and `available`:
- `onSelect(info | null, {cause})`, called whenever the selected card, its
  chosen row or the lit request changes, and with `null` when the selection
  clears. A change to the same card and row is not reported twice. `cause`
  says who changed it:
  - `pick`: the researcher, in the graph (a click, a key, the menu, Details,
    Find, **Request stack**);
  - `host`: the graph acting for the host: the stack of the request `show`
    names, lit on a new request or cleared when `show` names none, a new
    session clearing the selection, a setter called with `silent: false`, or a
    setter called before the graph was drawn, applied once it lands;
  - `replay`: the graph putting back what it had: a refresh keeping the
    selection or the lit request, or a layout redone after the view was
    hidden.
  The Flow workspace records no trail entry for `host` or `replay`.
- `onFollow(info)`, called on Enter or a double-click on a Wasm card. Without
  it a Wasm card opens in Sources, as before. Enter on a call row still
  follows the call.
- `hostKeys(event)`, asked on every key the canvas receives before it acts;
  `true` leaves the key to the host, unhandled. The Flow workspace passes
  its `flowWorkspaceKey`.

`info` is:

| Field | Value |
| --- | --- |
| `key` | `flowGraphNodeKey(node)`; for a chain card, its first member's key |
| `kind` | `javascript`, `eval`, `wasm`, `chain`, `request`, `navigation` or `cookie_write` |
| `name` | the card's name |
| `location` | the full location (URL, line and column, or the module URL and function), or `null` for a chain or an unresolved frame |
| `process_id` | the realm's process, from the node's context (nodes do not carry it) |
| `execution_context_id` | the realm's execution context, from the context, or `null` for an unidentified realm |
| `url` | the script or module URL, or `null` |
| `artifact_id` | the script or module artifact, or `null` |
| `function_index` | the Wasm function index, or `null` |
| `row` | the chosen row as `{index, site, op, target}`, or `null`; `site` is the text the row shows, such as `8:3` or `+0x2f` |
| `request` | the lit request as `{process, request}` while its stack is the highlight, else `null` |
| `on_request` | the app's request as `{process, request}` when its recorded stack walks this card, lit or not, else `null` |
| `callers` | every card on a drawn edge into this one, most stacks first, each `{key, name, kind, note, count}` with `note` the edge kind |
| `callees` | the same for drawn edges out of this card |

`show({session, request, unrecorded, stacks})` shows the view for a session
and the renderer request the app has selected; `unrecorded` names the selected
request instead when no renderer made it. `stacks`, when given, is how many
captured requests a script started, so an empty graph asks again when it
grows. `hide()` releases the canvas, the minimap and the drawing caches.

The panel returns, besides `show`, `hide` and `focus`, the methods below.
Its setters, `select`, `highlightRequest` and `setMark`, act for the host: a
change they make is never a `pick`. By default they are silent and their
return value is the answer; with `silent: false` the change is also reported
with cause `host`. One called before the graph is
drawn returns `null` and is applied once the graph lands, reported then with
cause `host`, since the call could not answer. After a layout the first of a
queued key, a queued or lit request and the kept card that is in the graph
wins, in that order.
- `select(key, {reveal = true, silent = true} = {})` selects the card that
  holds `key`, any member's key for a chain, and centres it unless `reveal`
  is false. It returns the card's `info`, or `null` when the key is not in
  the graph.
- `highlightRequest(request, {reveal = true, silent = true} = {})` lights the
  stack of the renderer request `{process, request}` and selects the row that
  made it. The stack is read on demand, so it returns a promise of that card's
  `info`, or of `null` when the request has no stack here, which clears the
  selection.
- `selection()` returns the current `info`, or `null`.
- `resize()` re-measures the stage after the host changed its size, such as
  when a pane opens, closes or is dragged.
- `setMark(mark | null)` marks the card a timeline sample points to, apart
  from the selection: `mark` is `{artifact_id, function_index, offset}`. The
  Wasm card with that module artifact and function index gets a dashed ring in
  the mark colour, and its row whose call site is at module offset `offset`, if
  it shows one, gets the mark's band. IDs may be numbers or strings; `offset`
  may be `null`. It returns whether a card took the mark; `null` clears it.
  The mark survives a refresh and shows on the minimap. It never changes the
  selection.

### Layout

`flow_graph_worker.js` reads the pages, builds the model
(`flow_graph_model.js`), folds it, sizes the cards and lays them out
(`flow_graph_layout.js`) in a Web Worker, and sends each result as typed
arrays. The page measures its fonts' advances and sends them, so a card is
sized from the same text it draws, and lands each page and fold in slices
that leave the page responsive. Where no worker starts, the page runs the
same pipeline itself. Expanding or folding a chain lays out again only the
band it is in, and the selected card stays where it was on screen.

**Layered layout:**
- Bands are ordered callers first over the calls between realms: realms that
  call into each other sit together, the busiest connected group first; a
  cycle between realms takes the best ranked one first, and a call back up
  into an earlier band is a back edge.
- Inside each band, cycles are broken by a depth-first walk over the realm's
  own calls. Cards are scheduled depth first from the heaviest roots, each
  into the first layer under all its callers that has room, so a chain of
  calls stays a column. A call from another realm never pushes a card down.
- A layer holds about as many cards as makes the band near square, never
  fewer than five; then a card with more callees than callers sinks toward
  them, and one with more callers rises, while a layer has room, which
  shortens the calls.
- A call longer than one layer is one segment with a slot in every layer it
  passes (Eiglsperger, Siebenhaller and Kaufmann), so ordering and placement
  cost grows with cards and calls, not with how far the calls reach. Nothing
  is capped.
- Each band is ordered by barycentre sweeps, each followed by a transpose
  pass that swaps side-by-side cards while that removes crossings. Crossings
  are counted exactly after each sweep (Barth, Jünger and Mutzel), and the
  order with the fewest is kept. On the benchmark sessions the sweeps remove
  about a third of the first order's crossings, and the transpose 1 to 3% of
  the rest.
- A band's width is bounded at twice its widest layer (`slack`). A call is
  placed as one node per layer it passes. Where the drawing with every call
  straight passes the bound, joints are inserted on the chains of spacing
  that put it there (jog insertion, as in VLSI layout compaction); a deep
  band stops after a fixed amount of work per node (`jogWork`) and keeps the
  rest of its width, rather than bending every call. Brandes and Köpf's four
  alignments are then compacted under the bound and balanced. One round of
  coordinate descent on the calls' weighted sideways length (Gansner,
  Koutsofios, North and Vo's objective, each layer solved exactly) moves a
  card over its callers and callees where its layer has room. Each call is
  then joined into as few straight runs as its neighbours leave room for.
- Bands are packed into columns in band order, toward a drawing 1.6 times as
  wide as it is tall (`aspect`), each band centred in its column at its own
  width.

**Triskel:** the layered layout is drawn first. When the backend serves
`POST /api/graph-layout`, each realm of 2 to 2,000 cards and up to 8,000
calls is then sent to [Triskel](https://github.com/triskellib/triskel) in the
background, smallest first, one realm per request and two at a time, with no
deadline, and each realm it accepts is swapped in, at most every 400 ms,
keeping the selected card (or the card in the middle of the view) where it
was on screen. While it runs, the status bar counts its seconds beside
**Cancel**, which stops the requests in flight and leaves every realm not yet
answered layered. A larger realm keeps the layered layout, and the status bar
offers **Lay out with Triskel**, which sends every realm whatever its size,
and a stopped one again, until the session changes or a run is stopped. No
realm is refused before Triskel answers: Triskel ranks each SESE region of a
realm on its own, so no measure of the realm alone bounds how narrow it draws
it. A refold that keeps a realm waits for the request already in flight for
it, and one that changes it stops that request. The client keeps Triskel's
last 64 answers by realm, so a new layout of mostly the same realms, such as
a chain folded or a refresh, sends only the realms that changed. A realm
takes Triskel's coordinates and waypoints unless Triskel would draw it more
than 1.6 times wider than the layered layout and over 1,400 px, or more than
1.6 times taller and over 1,600 px taller.
Triskel does not stack a wide fan of calls, and a call tree's breadth would
otherwise run off to the side. The layered layout also stays when Triskel's
answer is missing, failed or the wrong shape. Either way the bands keep the
layered order and are packed into columns and routed between the same way.
The status bar says `Triskel layout`, or how many realms it took, and hovering
it counts the realms still waiting and gives each other realm's reason.

Ten thousand cards lay out in under half a second in Node, fifty thousand in
under three. The canvas is one bounded backing store, released with the
minimap while the view is hidden, and only visible bands, cards and edges are
drawn, with no allocation per frame. A card is built and its text cut the
first time it is drawn, one row at a time. The minimap redraws its picture
only when the layout or its size changes; the lit stacks and matches are an
overlay, and the view box is drawn each frame. Cards drop their lift shadow
when more than 160 are in view, and the lit stack drops its glow past 600
edges. A refresh failure keeps the last graph under a banner.
The `reb://` stored-evidence window forwards the graph, its paths and its layout
to the bundled backend, so an ended session has the same graph as a live one.

## Pane sizes

Drag the shared borders in Traffic, Sources navigator, and Tools Decoder to
resize adjacent panes. Drag the gap between the workspace and the Console, the
Cross-references dock or the Agent dock to resize those: the workspace keeps
246 px above the Console and 540 px beside a dock, and the Console keeps 240 px,
Cross-references 260 px and the Agent dock 300 px. The workspace minimums are
what every screen lays out in: 246 px is the workspace's height beside the
default Console in the smallest window, where the Console has no room to move
and no divider, and 540 px keeps VM's handler listing and the Sources toolbar
whole. A dock's divider also runs beside an open Console, whose width it sets.
Below 1000 px a dock covers the workspace edge and has no divider.
Where the workspace is shorter or narrower than a screen's controls need, as
beside the open Console, a screen scrolls or wraps rather than cutting them
off: VM keeps its finding detail at 424 px (`--vm-detail-floor`) and Evidence
its observation list at 304 px (`--evidence-layout-floor`) and the workspace
scrolls, VM's handler listing stacks over the selected handler where its detail
is under 560 px wide, Flow keeps 200 px for its panes, and Analyst's columns
follow the workspace width, not the window's. A divider that retires while it
has keyboard focus (the window shrinks below its range) moves focus to the
first visible control of the pane it resized, so Tab continues from there.
The divider shows an accent on hover or keyboard focus; in the workspace gap the
gap itself is the line until then. Tab to a divider and use
the arrow keys along its axis; Shift changes the step from 10 to 50 pixels.
Home or double-click restores that split's default. Escape cancels an active
drag. Traffic saves wide column and narrow row splits separately. Sizes persist as
proportions in the local `origin-trace.layout.v1` preference, independently of evidence and backend state.

Minimum pane sizes keep controls and empty states usable. The Sources toolbar
stays one row (a rename field wraps below it); its narrow details overlay starts
below those controls and ends above the status bar. Saved widths are suspended when the
responsive layout stacks panes or lacks enough space. Returning to a wide window restores them. Handles follow scrolling and
are clipped to the active workspace. A handle reaches `--pane-divider-reach`
(4 px, set in `console_workbench.css`) from the split, centered in a grid gap where panes
have one (the workspace's 6 px gap leaves 1 px over each panel's edge), so a pane edge that holds controls or
scrolling rows keeps that strip clear: the Sources graph and linear split pads
the graph footer and starts the linear scrollport below it, so no row can
scroll under the divider. `pane_layout.js` owns the shared layout controller.
The two docks share one workspace column, so every split measures from the CSS
defaults before any applies its saved size, and the workspace splits are sized
before the panes inside them; no captured evidence is modified by resizing.

Captured WASM opens in Hex. **Inspect** lists every section, type, import,
export, data segment and function body of a module of any size, one row per
line with its original byte offset in the gutter. `wasm_inspection.js` reads the
rows 1,000 at a time from `inspect_wasm` as the editor moves, keeps 16 pages
per module, and asks the backend for the row at a byte when an offset link, the
map or Trace value reveals one. The first read indexes the whole module; it
shows elapsed seconds and **Cancel**, which stops the backend decode, and Hex
stays available. Function indexes include imports. **Find** in Inspect searches
the text of every row on the backend (`search_wasm_inspection`), says how many
matches the whole module holds, and moves to each match's page; in Hex it
searches the Hex text, and a query of whole bytes (`0061736d` or
`00 61 73 6d`) finds them with or without spaces, also across rows. Inspection headings and omission messages are excluded;
partial coverage stays visible. Failures provide **Retry inspection**.
The stored-evidence window forwards inspection, graphs, identification,
pseudocode, value flow, module comparison and the artifact map to its bundled backend,
so it runs the same Rust provider as HTTP. See [WASM Inspection v2](../../protocol/wasm-inspection-v2.md).

**More > Run offline…** on a captured Wasm module opens a dialog that runs one
function in the backend's local sandbox: the `wasmi` interpreter, offline, with
every import stubbed. Its banner says so above every field, and nothing runs
until **I confirm this captured function runs offline in the local sandbox** is
checked and **Run** is pressed. Choose the function (named and exported
functions first), give arguments as `i32 7, i32 5`, import stubs as JSON (an
import without a stub traps when called, so supply every clock or random
source), memory writes and reads as `offset:hex` and `offset:length`, and
optional fuel, deadline, memory and call-depth limits. The result shows the
outcome and phase (a trap names its kind; every limit is its own outcome), the
results, fuel used, every recorded import call with its arguments, and the
memory reads. Editing any field marks the result as one of the earlier fields
until the next **Run**. Captured names, values and bytes are text, never markup. Each run
is stored as a derived experiment record, not evidence. The stored-evidence
window runs it in its bundled backend. See [WASM run v1](../../protocol/wasm-run-v1.md).

**Inspect** also shows a library identification summary above the listing: a
**Toolchain** line (for example Rust, wasm-bindgen, Emscripten or WASI, each with
its confidence), **Constants** (known SHA, MD5, AES, CRC, ChaCha, Base64 and hash
tables or magic values, each with matched and total elements; a partial match
has a dashed outline) and the count of labeled functions. Every chip reveals the
byte its evidence rests on. **Details** lists each conclusion's evidence, the
functions that name a matched table, and the first 200 function label
suggestions with their category badges. A constant with no listed reference
says so without concluding the table is unused. The summary steps aside while
**Graph**, **Readable**, Compare or **Map** is open; the Graph's **Functions** menu badges labeled functions from
the report's first page of suggestions (the menu's count says when that page is
not all of them) and its filter matches their labels. Reports are requested only when Inspect or Graph opens,
cached for four modules, and shown as inert text; a failed read offers **Retry
identification** and keeps any earlier report. Labels are suggestions, never
captured or researcher names, and nothing is concluded from absence. See
[WASM Identification v1](../../protocol/wasm-identification-v1.md).

**Map** in the Sources toolbar shows one picture of the whole selected artifact:
a captured script, a Wasm module or a VM bytecode image. **Open map** on a VM
Bytes view opens the same picture for its retained image. Windows follow a
Hilbert curve, so nearby bytes stay nearby on the square. The title line states
the grid and the bytes per cell. **Entropy** colors each window by Shannon
entropy on a 0 to 8 bits per byte scale. **Kind** colors it by the dominant
recorded fact: Wasm section or data segment, string, VM instruction coverage, or
undecoded tail. Hover, or move the focused cell with the arrow keys, to read the
byte range, kind and entropy. A click or Enter opens that byte in Hex or the
Inspect disassembly, and a text script opens at its line. Every byte of the
artifact opens. The map is computed however long that takes: while it runs it
shows the elapsed seconds and **Cancel**, and a cancelled or failed map offers
**Retry**.

A window is marked high-entropy only by the 7.0 bits per byte test stated beside
the map. That mark says nothing about compression or encryption. Windows are
never shorter than 256 bytes, because Shannon entropy over W bytes cannot exceed
log2(W), so small windows make the 0 to 8 scale meaningless. A short artifact
gets a smaller grid instead. See [Artifact map v1](../../protocol/artifact-map-v1.md).

The map costs fixed memory. The backend reads the stored artifact in chunks and
returns one summary of at most 16 KB per mode, whatever the artifact size. The
page keeps two cell arrays and one image for the current artifact only and
releases them when the map closes, the selection changes, Sources is left or the
session changes. A stale request is cancelled. The page keeps no artifact bytes.

## Evidence investigation and metadata packages

Open **Evidence → Inspect observations & artifacts** in the Requests inspector,
or **Evidence** from Flow. The initial view leads with the selected request,
a bounded recorded-observation list and an independently scrolling record inspector.
It separates the request's own records (its lifecycle, its header, body, cookie
and target records, and the receiver's outcome of each of their artifacts), other
records linked by a recorded parent, matching nonzero
session/process/navigation/frame context, and unlinked records. A parent is a
record of the same process, except where the browser records the outcome or the
request of a renderer's record: that parent is in the renderer it names. The
summary counts linked records and exact artifact references, "in view" when the
session holds more records than the range. The outcomes of a request older than
the range are read once by its request ID, and the summary says while that runs
or why it failed.
The compact request summary keeps the missing-parent count and unknown coverage
visible beside the reading panes.
A context match never establishes causation, value flow or request ownership.

The inspector exposes the operation, the decoded fields of a fixed-layout payload
above its raw hex, the recorded outcome, monotonic time and exact artifact
reference. A list row shows a binary record's URL or first decoded fields.
Identical bytes are stored once, so a body record can name an artifact whose URL
is another request's; the inspector says so. API/property markers do not
supply arguments, return values, exceptions or Promise settlement. Observer,
placement, producer and historical build remain unknown. IDs and original hashes
are available in **Provenance & exact identifiers**; they do not crowd every row.
**Coverage & gaps** separates missing parent references, queue markers, sequence
holes, arrival discontinuities and which range of the store is in view without adding
them into a loss total or inventing capture completeness. Numeric holes are counted
from sorted unique session/process IDs, so a later-arriving record can fill one;
absent numbers alone do not prove capture loss. Long request headings ellipsize
with their full displayed text in a tooltip. Coverage opens a bounded, keyboard-
scrollable disclosure above the workspace and never consumes the pane height;
Escape closes it and restores the summary focus. Request and linked records are
listed by their recorded time, the other groups in retained order; neither is a
cross-process execution timeline.

The view holds one range of up to 5,000 stored records at a time: the newest,
which each poll replaces, or an older one. When the store holds more, the range
bar above the list says where the range lies in the stored session, by byte
position, and **Oldest**, **Earlier**, **Later** and **Newest** move through it
with the event route's `after` and `before` cursors (`GET /api/events`), one read
at a time; a newer move supersedes a read still running, a failed read keeps the
view and says why, and a read that reaches the end of the store is the live newest
range again. A clear or another store returns to the newest range, since cursors
do not survive it. The selected request's own lifecycle records, read by ID from
the request index, stay in view in every range, and **Show the records around
it** moves to the range that holds one. **Inspect recorded parent** finds a parent
that is not in view the same way. Artifact references resolve against the whole
catalog. The view renders 50 observations per page. The filter covers the records
in view: operation, payload, decoded fields, artifact URL, and `event`, `process`,
`request` or `artifact` with a number. An artifact ID it does not match can be
looked up in the stored session from the empty list. Arrow keys, Home and
End move through the displayed order. At 760 px and below, **Observations / Selected
record** switches between full-width panes. Unchanged refreshes preserve inspector
DOM, disclosures, focus and scroll. Eviction explicitly clears the selected record
without silently substituting its neighbor. Selecting a new valid record clears
that selection notice independently of refresh errors. Inspecting a parent
outside the current filter preserves the search/scope draft and clearly labels
the visible parent details as outside it. Empty and failed-refresh states stay
visible; already retained observations remain inspectable after a refresh failure.

**Open captured source** requires a unique session/artifact descriptor, SHA-256,
original byte size and the approved shared investigation adapter. The adapter opens
original Sources passively and preserves shared Back history; URL matches never
substitute. Builds without that adapter show a visible unavailable explanation.
Reads are `GET /api/events` only; this tab adds no capture, analysis or
execution. In a window 800 px high or less, the request summary takes two lines,
the filter shows no labels above it and the count shares the pager's row, so the
list has room for more records. Final composed
release acceptance must exercise the working adapter with the Sources ownership
repairs rather than accepting the unavailable standalone state.

**Metadata package** opens the existing selection/export/validation workflow as a
secondary mode. **Return to observations** retains the observation selection and
scroll. Highlighting an observation never selects it for export. Leaving package
mode retires pending package ownership, just as leaving Evidence does.

Choose individual native event identities
(session, process and sequence) or artifact identities (session and artifact).
The selected-request view uses only that request's attached native records;
synthetic gap rows are not export identities. **Retained events** lists the
stored range the investigation view shows: the newest records, or the older
range **Earlier** and **Oldest** read by cursor. **Retained artifacts** lists
every descriptor of the loaded artifact catalog. Each view shows 50 candidates
per page. The pager stays above the viewport-bounded list. **Limits & privacy** holds the
longer coverage and disclosure explanation without crowding the selection view.

Nothing is selected automatically. Selection spans pages, ranges and views, and
holds any number of events and artifacts. **Selected identities** keeps the
exact keys inspectable if their rows leave the view. **Clear selection** removes all keys;
changing the selected request also clears the selection and any prior result.
Refresh does not silently choose a replacement. A missing selected identity
fails export rather than substituting a neighboring record.

**Export selected metadata** explicitly calls the local guarded exporter and
then validates the returned original bytes. It never stops a writer, changes
capture settings, creates a guard for a legacy store, or retries automatically.
An active writer, changed source, unsupported store or failed integrity check
has a visible error. The export reads the whole of both stores, however large;
it shows its elapsed seconds and stops when **Cancel** is clicked. Supported stores must be quiescent under
the existing cooperative leases; see the [package contract](../../protocol/evidence-package-v1.md).

Alternatively, choose a metadata JSON file of any size and click **Validate
original bytes**. Duplicate members, invalid UTF-8, BOMs and whitespace reach the
Rust validator unchanged. The UI parses only an accepted document for display.
Validation neither imports evidence nor runs code, fetches references or uploads
data outside the local service. An operation has no deadline. A package
response is read whole; a validation result is read into one 64 KiB buffer,
which its 64-issue list fits, and more than 65,536 transport chunks are
refused. Reads yield every 256 chunks so cancellation tasks run; cancellation
does not wait for an underlying producer's cleanup. Cancel, Escape, a changed
selection/request or leaving Evidence retires the pending result and stops the
local service's work.

A valid package is internally consistent, untrusted metadata, not authenticated
evidence. A supplied file's provenance and export-time verification remain
unverified claims. The view separates selected metadata, retained-source scan,
unknown/partial capture, reference resolution and scoped loss observations.
Queue-drop counts and sequence holes are not added into a unique loss total.
Historical builds, capture settings, authorization, observer regime and epochs
remain unknown. API markers do not prove return, throw, WASM trap, reentry or
Promise settlement. Event-time context does not identify the current live page.
Records, references, gaps and issues are paged; captured strings remain text.

No save or clipboard action is automatic. In the browser development UI,
**Download validated package** requests a download of the exact validated bytes;
check the browser's download UI for completion. The native WKWebView has no
reviewed download adapter, so Download is disabled with a visible explanation.
**Copy validated metadata** is an explicit JSON-text clipboard action and reports
clipboard denial without claiming a save. Live and stored-evidence windows of the
app both use the bundled Rust backend.

The browser-free contract and DOM-fixture tests run under `make lint` via
`node tools/check-origin-trace-debugger.mjs --field-provenance-only`. These tests
cover byte preservation, identity, bounds, interruption, focus ownership and
explicit saving; they do not establish rendered, native clipboard or macOS
packaging acceptance. Interactive QA must additionally inspect keyboard use,
50-row paging, independent panel scrolling and controls at desktop and narrow
widths, plus Cancel/Escape, Back/reopen, file replacement and late responses.

All native HTTP entry paths, including an explicit loopback `--ui-url` without a
query, normalize to one `native=1` marker. Unrelated encoded/repeated query
parameters are preserved. Stored native loads also carry the marker; ordinary
browser URLs without it remain browser mode. `make app-build` exercises the
actual compiled Swift normalization helper before signing, without starting an
application window. This helper check does not establish native clipboard or
rendered WebKit behavior.

### Sources document ownership and recovery

Opening a file reads its preview only. **Deob** explicitly starts inert static
analysis; entering Sources from another workspace never starts it. Analyzer
responses must match the submitted artifact, its session, SHA-256, source byte
size, intrinsic assumptions and original-source map. SHA-256 is recomputed over
the returned original text. Missing, loading or truncated previews cannot
authenticate analysis. Replacing the preview owner retires pending results.
Changed or closed owners cannot accept a late response, and analyzer text never
replaces the original preview. A failed explicit retry preserves only the last
successful analysis for the same identity. URLs are display/search hints, not
proof of ownership.

Artifact catalog refreshes preserve an exact pending preview owner. Changing
its session, hash or descriptor retires that read. Preview failures show
**Retry source**; they do not silently retry during refresh. A preview reads the
whole artifact, whatever its size, in one request to the content route (the
backend hashes the whole file for every range, so one request is the cheapest
way to read it all), streamed through the Facts reader. While it reads, the
editor says how many bytes have arrived and then that SHA-256 is being checked,
with **Cancel**; there is no deadline. A cancelled read keeps the stored
artifact and offers **Retry source**. Cancellation retires ownership without
waiting for a stalled producer's cleanup. Full artifact previews verify SHA-256
when WebCrypto is available; text that is not valid UTF-8 shows with
replacement characters and is visibly a lossy preview. Exact byte navigation
still belongs to the Facts verified-original reader.

Find in Sources searches the whole document, text or hex, 64 Ki UTF-16 units
at a time in 12 ms slices between frames, so typing stays responsive in a file
of any size. It keeps one match count per chunk (memory proportional to the
document, not to its matches), shows `N of M+ matches · finding X%` while it
runs and the exact count when it ends, and re-finds a match by rescanning its
one chunk. A match on a page that is not mounted opens that page. Changing the
query, the file or closing it cancels the search.

The editor retains at most eight preview owners and 32 Mi UTF-16 units of
preview text across captured files. The selected owner is pinned; older preview
bytes can be evicted while their tab and immutable catalog metadata remain.
**Retry source** or reopening the file loads it again. Closing a file cancels its
preview/Deob reads and releases its preview, Deob and formatting cache entries.
Tab, navigator, Quick Open and retry handlers retain descriptors only; obsolete
empty/retry controls are removed when the editor becomes ready. Hidden UI
closures cannot keep evicted preview or analysis payloads alive. This never
deletes captured evidence. Canvas thumbnails and the existing bounded
Facts/WASM inspectors retain their separate ownership contracts. Hex (Wasm
modules and guest bytecode) shows every retained byte: the editor keeps the
verified bytes and formats 1,000 rows at a time as it moves, with addresses
wide enough for the whole module, and the status bar names the byte under the
caret. Inspect's byte links and the entropy map open the row of any byte.

Deob retains at most eight documents, 16 MiB of original/derived UTF-16 text and
250,000 map segments and 32 MiB of serialized response data in total. In-page
formatting retains at most eight layouts and 64 Mi UTF-16 units of input and
output text; Oxc layouts at most four (16 pages each in Sources, or one whole body) and 64 Mi units. The newest layout is kept
even when it alone exceeds its budget. These are explicit text/entry
budgets, not JavaScript heap or process-RSS guarantees. The editor DOM and Facts'
independently verified original also use memory; no duplicate history of source
bytes is introduced.

Unchanged source/representation refreshes keep the editor DOM, scroll, Find
occurrence and focus, including enabled original-source map links in pretty or
derived views.

Cross-workspace callers can pass the investigation-navigation v1 tuple to
`selectArtifact(id, line, {identity})`: `{type:'captured-artifact', session,
artifact, sha256, bytes}`. `sourceArtifactIdentityMatches` advertises this guarded
receiving boundary. Selection returns false before any read when that identity
is stale or the artifact ID is globally ambiguous. When shared investigation
navigation is present, callers should continue using its `openInvestigation`
adapter and bounded Back/Forward trail.

### Compare supplied packages

Evidence still opens on recorded observations. Open **Metadata package**, then
**Compare supplied packages**, to choose two local metadata JSON files and click
**Compare metadata**. File selection alone makes no request. This secondary view
uses the same reviewed local API and bounded reader; it does not export selected
observations, capture more data or save files automatically. The two inputs are
independent of the current observation selection.

Comparison keeps declared metadata differences, scoped references and unknown
capture/observer coverage distinct from raw-byte verification or equivalent
behavior. Failed or malformed replies preserve the last accepted result. Close,
Return to observations, leaving Evidence and a changed request retire pending
ownership while preserving the local file drafts. Ordinary refresh does not
remount the controls, change drafts or rerun a comparison. Starting from Compare
or a paging control moves focus to enabled Cancel while that trigger is disabled.
Completion restores the Compare control only if Cancel still owns focus; newer
focus choices remain untouched. Escape cancels active work; a second Escape closes comparison and returns focus to its explicit entry.
A departing document disposes the owned component; BFCache suspension cancels
work without discarding drafts. Navigation history contains only view metadata,
not file objects, exported keys, comparison buffers or approvals.

Comparison works in browser HTTP and in the native application's live and
stored-evidence windows. A page opened from a file has no backend: it says so and
mounts no comparison file inputs. macOS runtime and packaged asset acceptance
remain separate checks.

## Float32 comparison

Open Tools → Float32 comparison to inspect exact hexadecimal binary32 words,
base64 bytes, or a selected retained artifact. Declare byte order, channels and
frames; optionally enable a reference. Inspect / compare is explicit. Raw bits,
signed zero, NaN/Infinity counts, input digests, finite deltas/ULP and caller
tolerances remain distinct. Sample pages do not narrow full-buffer metrics.
Buffers and artifacts of any size are compared whole: the notice counts the
seconds a comparison runs, and **Cancel** stops it, in the backend too.
Edits, cancellation and failures keep the last report visibly stale.

This uses the local Rust backend, including live native sessions. Stored-evidence
native mode displays its limitation. No sample capture, audio graph collection,
platform identity, normalization, spoofing or target execution is added. See
[the versioned contract](../../protocol/float32-comparison-v1.md).

The existing VM findings view now includes an explicit local [execution semantics workflow](../../protocol/vm-semantics-v1.md): bounded trace import, state changes, opcode candidates and hypothesis counterexamples. It preserves existing detection findings and does not claim native guest-opcode capture.

In the VM workflow, opcode support and hypothesis counterexamples link to an
exact retained step. Inspect structured PC, register, stack and sparse-memory
before/after cells; Changes only hides unchanged snapshots. Select a location
to page through its retained occurrences (not inferred reads or writes).
Previous/Next visits retained steps, including across explicitly incomplete gaps.
Raw audits remain collapsed. Unknown null, absent cells and known zero remain
distinct.

An optional second local trace supports a deliberately selected two-step
comparison. Choose each step and press Compare selected steps; there is no
alignment by sequence, PC, opcode or hash. Both exact input-file SHA-256 digests
are separate from supplied artifact-hash claims. A supplied native backend label
does not authenticate capture. Equal snapshots never prove semantic equivalence.
Native canonical fixture traces remain a separate format, with no lossy importer.

Structured state and manual-comparison views show at most 64 location rows per
page, with visible ranges, totals and Previous/Next controls. Opcode groups,
support-step links, validation links and hypothesis mismatch rows also use 64-item pages; location
occurrences use 16. Paging keeps the exact step and selected location; page
controls restore keyboard focus after rerendering. A counterexample link reveals
its first mismatching observed location even when it is on a later page, showing
all locations for that explicit navigation. Raw audits and CLI reports retain
all cells, including the maximum 706 state / 1,218 comparison locations.

### Retained execution workspace

Within VM investigation, **Findings / Execution** switches between two
mounted views. Finding selection, detail scroll and source actions remain in the
Findings view; incoming finding navigation returns there. Identical or failed
analyzer refreshes update the status notice without rebuilding retained findings,
so a poll finishing in another VM mode preserves the same nodes, focus and scroll.
Changed findings, selection and source availability still update the view.
Imported traces never bind themselves to a finding by a supplied ID or hash.

Execution uses the remaining workspace height. At 1,100 px usable width it shows
trace/opcode navigation, a dominant **Retained execution listing**, and the
synchronized selected-step inspector. At 760–1,099 px navigation becomes a
closeable drawer; below 760 px **Listing / State / Evidence** selects one pane.
These thresholds use workspace width, including when the surrounding app changes.
The existing Console remains separate. Occurrences, validation, manual comparison
and complete raw audits open in a contextual area that starts closed.

The workspace has one compact action toolbar and three labeled areas: Navigation,
Execution and State. Paging stays below the listing; provenance and advanced
analysis open on demand. Selected instructions have an accent rail, and changed
snapshot cells have a separate tint plus a literal changed label. These cues do
not infer reads or writes. Full instruction bytes remain unavailable; PC units
remain adapter-defined. The short-height layout scrolls rather than shrinking
the listing or text.

Rows preserve increasing exact sequence IDs, including repeated PCs and explicit
retained gaps. The 64-row pages never choose another step. Literal filtering over
supplied sequence/PC/opcode/operand text and opcode filtering preserve selection;
**Reveal selected step** clears a filter that hides it and returns to its page.
Filtered-out retained observations are labeled separately from missing execution.
With a row focused, Up/Down, Home/End and Page Up/Down select exact matching rows
across pages; Enter inspects that row. **Back to selected row** restores it. No
shortcut runs code, and editor/IME and application history shortcuts are unchanged.

**Instruction**, **Registers**, **Stack** and **Memory** use one selected-step
report. Instruction includes a paged complete snapshot overview; other tabs filter
its exact namespaces. Selected locations remain marked and linked to retained
occurrences. The instruction size is supplied in adapter-defined PC units. Opcode
hex is only the supplied 1–8-byte field, not a verified complete instruction
encoding. Full instruction bytes and operand-byte layout are unavailable; the UI
never reconstructs bytes or treats a PC as a source offset. A fitting candidate
remains **Inferred**, multiple candidates **Ambiguous**, and no fit **Unknown**.

**Provenance and limits** exposes complete supplied identity, coverage and hashes.
The selected-step raw audit now contains the complete shared report, including
instruction size, identity, coverage and all cells, plus the exact input-file
hash and the existing observed-changes view. This is UI audit completeness only;
the trace schema and existing offline CLI envelopes are unchanged.

The existing `node tools/check-vm-semantics.mjs` controller suite also covers the
256-row listing, four pages, large exact IDs, repeated PCs, filter/selection
independence, keyboard navigation, namespaces, durable occurrence-close focus and
100 bounded paging actions. The full Requests rendered gate retains its previous
assertions and adds workspace/Findings/source round trips and 1440/1024/760/600/360
layouts through `tools/check-vm-semantics-ui.mjs`. Controller checks do not establish
rendered or native acceptance; run the rendered gate on a sandbox-capable browser
and inspect the packaged macOS app, including desktop 200% zoom.

### Observed execution path

In the **Execution** toolbar, **Listing / Path** switches the same retained
execution pane between rows and an observed occurrence graph. The right-hand
State inspector, exact selection, filters and 64-item page remain synchronized.
At narrow widths, choosing Path reveals it inside the existing Listing pane;
Enter opens State, and **Back to selected row** returns to the exact path node.
The tab pair supports Left/Right/Home/End. Nodes support the same Up/Down,
Home/End, Page Up/Down and Enter keys as the listing. Switching views never runs
code or changes the selected sequence.

Each node retains sequence, supplied PC/opcode/operands, evidence references,
and candidate meanings. Repeated PCs remain separate occurrences. Arrows join
only consecutive recorded sequence IDs. Missing execution has an explicit gap;
filters and page boundaries label hidden observations without shortcut edges.
Observed PC movement is separate from unknown branch alternatives. The graph
is not a static CFG, and neither supplied continuity nor matching candidate
semantics establishes completeness, causal dependence or equivalence.
Trace identity remains visible in the path summary; **Provenance and limits**
retains the complete supplied identity, coverage and exact import-file digest.

The bounded shared `observedPath` model and the offline `path` command are
specified in the [VM semantics contract](../../protocol/vm-semantics-v1.md#observed-execution-path).
The UI adds no capture adapter or new production asset. Imported traces from
any admitted backend retain their supplied-provenance limits; owned fixtures
are acceptance data, not a requirement on the investigated VM.

### Static bytecode analysis

In the top-level **VM** tab, **Static bytecode** accepts an independent local
`reb-vm-definition-v1` definition and `reb-vm-bytecode-v1` image. Choose both JSON
files, then **Analyze**. The separate **Owned example** loads authored loop/branch
inputs for an explicit analysis; it is not a capture and does not execute a VM.
Findings, the traces and observed Path of Execution, and Live fixture keep their existing independent inputs and controls. Active live Stop
and Pause controls remain reachable while static bytecode is visible.

The definition declares literal one- or two-byte opcodes, operand widths,
endianness, register/stack architecture, supported fixed semantic operations and
control-flow targets. The image declares entry byte offsets and up to 64 KiB of
hex bytes. Each JSON file is bounded to 1 MiB. Linear decoding stops explicitly
at an unknown opcode, truncated/invalid instruction or the 4,096-instruction
budget. Undecoded bytes have no synthesized instruction or pseudocode. This is
bounded declared-ISA analysis, not arbitrary-VM recovery or general decompilation.
See [Static VM analysis v1](../../protocol/vm-definition-v1.md) for the exact schema,
supported operations, static-CFG assumptions and offline commands.

The main address listing pages at 64 instructions and retains exact byte ranges.
Select a row to synchronize **Instruction**, instruction-linked **Pseudocode**,
and **Static CFG**. CFG cards show instruction-level nodes, declared directed
edges and explicit unresolved targets; they do not claim recovered basic blocks
or observed execution. Unknown semantics stay unavailable. Declared reachability,
full byte decoding and equal hashes cannot prove runtime behavior, completeness
or equivalence. **Inputs and limits** distinguishes exact JSON-file SHA-256,
canonical definition SHA-256 and decoded-image-byte SHA-256, exposes diagnostics,
and keeps complete raw audit text available in bounded pages.

Literal filtering does not change selection. **Reveal selected** returns to its
exact address; CFG and pseudocode links do the same. With a listing row focused,
Up/Down, Home/End and Page Up/Down navigate matching instructions; Enter opens
details. Detail tabs use Left/Right/Home/End. At less than 760 px of actual
workspace width, **Addresses / Details** switches panes and Escape restores the
selected address. Short and narrow layouts scroll the workspace and preserve
live safety controls. Valid replacement inputs invalidate prior analysis;
rejected imports preserve it, and Clear invalidates pending reads and hashes.
Nothing is fetched, uploaded, run, or bound to findings by a supplied ID.

`node tools/check-vm-static-ui.mjs` runs authored controller/DOM checks. Its
exported rendered flow is part of the integrated browser gate, covering the
16-instruction example, at least 12 visible desktop rows, mode round trips,
responsive focus/scroll and authored live-control coexistence without native
commands. DOM checks are not rendered or packaged-app acceptance; run the browser
gate and inspect the macOS app, including actual desktop 200% zoom.

### Live fixture controls

Open **VM tab** without a captured finding. The workspace also offers **Live fixture** when the Rust backend has the
bundled `OriginTraceOwnedVmFixture` helper (development binary:
`build/reb-native-vm-fixture`). Create explicitly chooses the fixed register or
stack program and starts paused before instruction one. Run, Pause, Step, Stop,
Reset and Close control that actual native helper. Imported execution traces
remain inert. Controls remain reachable across the VM workspace while a session
exists; leaving VM stops status polling but does not pause execution. Runs expire
after 60 seconds including paused time.

The native state inspector preserves full unsigned 64-bit strings, evidence
classification, initial state, separate live/history selection and recorder loss.
Declared fixture opcode names do not imply recovered semantics for captured VMs.
See [the public contract](../../protocol/owned-vm-debugger-v1.md) for identities,
uncertain outcomes, explicit recovery and API discovery. Stored-evidence native
mode reports these controls unavailable; use a live workspace.

`node tools/check-owned-vm-debugger-ui.mjs` exercises authored response/controller
cases. Its exported rendered flow requires the real backend and helper. Neither
an authored browser harness nor a DOM model substitutes for native end-to-end
acceptance, keyboard/focus QA or packaged-app execution.

### Colored VM controls and compatibility example

VM action, selected and changed-state colors have distinct dark/light palettes
with text and focus contrast checks. Labels and explicit change markers remain
visible. See [the owned compatibility example](../../docs/development/vm-compatibility-demo.md)
for a small source-derived 16bitjs ISA example: generate 14 recorded transitions,
import them through the existing trace input, and inspect call/return, multiply,
memory, stack and a taken branch. It is an owned fixed-program fixture, not the
upstream runtime or unknown-code decompilation.

### Per-build contextual VM analysis

**VM → Contextual** is an independent offline workspace for supplied
`reb-vm-contextual-definition-v1` definitions and hash-bound
`reb-vm-contextual-image-v1` images. Import both JSON files, optionally import
`reb-vm-contextual-evidence-v1` observations, then choose **Analyze build**.
Every input is strict UTF-8 JSON, at most 1 MiB. The image is at most 64 KiB.
No input is executed, fetched, uploaded, or automatically attached to findings.
**Clear** removes these local inputs; **Remove evidence** returns to declared-only
analysis. Invalid imports preserve previous valid inputs; valid replacements
invalidate the previous report and any pending analysis.

The linked workbench keeps a searchable, paged context listing beside an
inspector with **Instruction**, **Pseudocode**, **Edges**, **Evidence**, and
**Inputs and limits** tabs. Filtering does not change the selected context;
**Reveal selected context** clears the filter and returns to its page.
Resolved declared-edge buttons navigate only to an exact supplied PC/state
context. Inputs collapse after successful analysis and remain available in the
input disclosure. The application Search and Navigation menus target this mode.

Contexts are keyed by byte-offset PC and decoder-state identity. The same opcode
or PC can have different supplied meanings in different states. Missing mappings
or state remain explicit unknowns and stop only that context. Select a context
to see ordered macro operations, abstract pseudocode, declared outgoing edges,
separately labelled supplied observed jumps, and event/capture/run/context
references. All context, jump, reference and diagnostic lists are paged. Unlinked
events remain inspectable under **All supplied event links**; they never borrow
a nearby instruction or invent an adjacency edge. Matching a declared edge does
not verify semantics, evidence authenticity, completeness or equivalence.

The supported contract is declarative, hash-bound per-build decoding and linking
explicit supplied observations. It does not recover vendor VM definitions,
decrypt images, extract keys/seeds, capture a vendor runtime, or bypass anti-debug
checks. Vendor compatibility remains unverified. Existing **Static bytecode**,
**Execution**, **Findings** and **Live fixture** workflows remain
independent, with live safety controls preserved when switching modes.

Authored examples (not runtime captures) are in `tools/fixtures/vm-contextual/`:

```sh
node tools/vm-agent.mjs analyze-contextual \
  --definition tools/fixtures/vm-contextual/definition.json \
  --input tools/fixtures/vm-contextual/image.json
node tools/vm-agent.mjs link-contextual \
  --definition tools/fixtures/vm-contextual/definition.json \
  --input tools/fixtures/vm-contextual/image.json \
  --evidence tools/fixtures/vm-contextual/evidence.json
```

The CLI enforces regular non-symlink file bounds, preserves exact source hashes,
and makes no network requests. See [contextual decoding](../../protocol/vm-contextual-v1.md)
and [runtime evidence linking](../../protocol/vm-contextual-evidence-v1.md).
`tools/check-vm-contextual-ui.mjs` covers controller/CLI boundaries; its rendered
flow is part of the existing browser gate, not macOS packaged-app acceptance.

## Owned opcode experiments

VM Lab's exact owned-source workspace offers an explicit isolated native
experiment for declared addition and nonzero branch. Enter fixed inputs 7 and 5
and the expected selected value/next PC, then choose Run isolated native
experiment. Read saved results does not execute. Results show tested inputs and
do not generalize; unsupported inputs are retained without execution. See
[the strict contract](../../protocol/owned-opcode-experiments-v1.md).

## VM analysis packs

**VM → Analysis packs** exposes the same data-only ranking and build-comparison
functions as the offline `origin-trace-vm-pack` CLI. Import local JSON, specify
exact interpreter artifact IDs for comparison, then explicitly apply or compare.
No imported code executes. Invalid schema, stale digests and undeclared source
families are rejected. A request runs until it is done or **Cancel** stops it,
with its elapsed seconds in the status; Clear, the whole report and complete
report download are available. The app's live and stored-evidence windows both
send the request to the bundled Rust backend. See the
[versioned pack contract](../../protocol/vm-analysis-pack-v1.md) for limits and
agent-facing `vm_pack_apply`/`vm_pack_compare` routes.

Analysis-pack reports use a searchable, paged listing with a linked row and
provenance inspector. All returned rows remain reachable; the complete report
export preserves the exact backend response. UI filters and paging do not
change the analysis or its original evidence.

## Opcode evidence ledger

The VM **Opcode ledger** workspace imports exact definition JSON and a bounded
ledger JSON locally. The JSON editor exposes all researcher fields, including
handler byte locations, operand notes, source/test citations and unresolved
questions. **Create empty ledger** binds a new draft to the exact definition
source SHA-256 without inventing entries. It refuses to replace nonempty work.
**Validate ledger** uses the same schema and identity checks as the agent's
`opcode-ledger` command; with a file missing, it names what to load first.
**Export validated ledger JSON** downloads only the validated ledger, with no
extra analysis envelope; edits invalidate export.
In the native shell, **Copy validated ledger JSON** explicitly copies that same
validated document to the clipboard instead. Clipboard refusal leaves the draft
intact and displays an error; native Blob downloads are not attempted.
The searchable coverage listing pages through every declared opcode and links
the selected row to its full researcher entry and definition provenance.
The inspector's edit action opens the existing JSON draft; it does not infer
meaning, generate citations or change test outcomes. Filtering and selection
do not modify the draft or the validated export.
Previous coverage remains visible but is explicitly stale after edits or errors.

Coverage counts declared opcodes, never runtime execution or verified meanings.
Observed/inferred labels, citations and test outcomes remain supplied assertions.
Nothing executes imported code, fetches references, runs tests, promotes VM
semantics, persists inputs automatically or uploads data. Review private data
before exporting. See [ledger v1](../../protocol/vm-opcode-ledger-v1.md).

## VM findings workbench

Effects, Reachability, Host links, session sources, byte attributions and
selected retained samples page through all retained data in groups of 32. The
Bytes view offers every retained snapshot; the compact handler listing keeps its
four-sample preview. A workspace with `sampler-unavailable` says static-only:
host links keep `dispatch-samples-unavailable` and `guest_position` null, and
the static handlers stay listed. Session sources lists same-session stored
artifacts only. `chrome://` rows are browser-UI noise. Shared session is
correlation, not loader provenance, and never a guest position. Operand width
zero means unknown, matching the producer contract. Source locations show exact
retained byte ranges without guessing a source line number.

Findings opens retained evidence for the selected finding. The handler listing
sits beside explicit Effects, Bytes, Reachability, Coverage, Unknowns, and
Experiment panels. Panel switching only changes the view; the isolated
experiment still requires its separate explicit run action. Handler highlighting
does not establish an opcode binding or filter the finding-wide analysis.
Execution, Live fixture, Static bytecode, and Contextual remain separate modes with their existing ownership and execution controls.

The collapsed **Explore a built-in VM example** is an authored
fixture demonstration, not the active capture. Its replay only reveals fixed
fixture transitions. Back/Forward, Go to PC, and arrow/Home/End listing navigation
share the selected instruction with State and Evidence & source. PC units are
instruction indexes; gaps, unknown bytes, unconfirmed effects, and refused
source digests remain explicit. The example never supplies capture provenance.

### Full-page VM navigation check

`node tools/check-vm-full-shell-ui.mjs` loads the shipped page contracts with
authored loopback responses and validates its literal parser and HTTP
contracts without a browser. Rendered VM composition is covered by
`make rendered-ui-check`.

The desktop Findings layout keeps the program navigator, handler listing, and
selected-handler inspector together above a bottom analysis dock. Handler click
or arrow-key selection updates the inspector's exact source range, evidence
class, sample count, retained positions, and notes. These are handler candidates,
not invented guest instructions. The bottom analysis panels remain scoped to
the finding; selecting a handler does not narrow or reclassify them. Detection
scores and artifact identity stay in a compact strip; full detection evidence
and provenance are available in a disclosure beneath the workspace. Narrow or
short windows offer a **Findings and handlers** disclosure. Open it to
browse the lists, listing and selected handler in one full-width scroller;
close it to show the analysis dock. Its complete header stays visible in both
states, and switching dock tabs never resizes it. The example disclosure keeps
its own row above the status bar.
Analysis content scrolls within the dock and ends at its wrapping bottom tabs.

### Compact pack and ledger workspaces

Analysis packs and Opcode ledger put local file selection and structured results
first. Expand **Compare two builds** for the comparison workspace inputs and
exact artifact IDs. Pack reports show paged ranking/comparison tables whose
cells show the start of a long value and whose inspector shows all of it;
**Inspect raw report JSON** shows the whole original response in the shared
code view and the export keeps the complete exact response. Numeric identities too large for exact browser
number display are labeled **See exact JSON**, never silently rounded.

Ledger JSON editors are collapsed beneath coverage. **Create empty ledger**
opens the ledger editor for deliberate authoring. Coverage separates opcode,
evidence status, asserted meaning and supplied test outcome; definition hashes
remain available under **Definition identity**. These presentation changes do
not alter schema checks, research assertions, cancellation or export boundaries.

### Exact request VM candidates

Related VM candidates on a native Traffic row sends the complete request root
(session, process, request ID and sequence). Only findings whose response body
has an acknowledged producer-backed creator chain are shown. Same-frame request
IDs remain labeled correlated context, never exact linkage. Empty or conflicting
chains produce no request findings; a new selection cannot retain findings from
an older request, and late responses cannot replace a newer selection.

Incomplete-root rows remain in Traffic with an explicit unlinked notice.
Use the VM workspace navigation for session-wide analysis. Existing captures
without the new browser artifact-parent event remain unlinked. Generated/runtime
allocating-source artifacts do not gain network ancestry from equal URLs or bytes.
This relation identifies captured source, not executed guest VM instructions.
See [exact request selection](../../protocol/http-api.md#exact-native-traffic-to-vm-selection).
