# Investigation notebook v1

The notebook stores researcher-authored names and notes beside exact retained
references. It is not an evidence package, capture archive, authenticated finding,
replay recipe, or restored runtime session. Original evidence remains owned by
its existing store and readers. See [SAFETY.md](../SAFETY.md).

## Persistence and scope

**Notebook** in the application toolbar opens an explicit local library view.
**Create notebook** saves a new ordinary Local Analyst file with
`kind: scratchpad`, `language: json` and a `.reb-notebook.json` suffix in the
Analyst root folder. Existing scripts, scratchpads and folders are preserved.
The existing runner accepts only `analyst-script` files: a notebook cannot run.
Saved notebooks remain visible and editable as JSON in Analyst.

This is the existing permission-restricted, atomic, generation-checked Analyst
library, not browser localStorage. It is library-wide and can contain research
from several sessions/profiles. The dialog discloses this scope before saving.
Opening it does not select a profile or make a reference valid for a live page.
The [shared writer lease](workspace-writer-lease-v1.md) serializes native Swift and
Rust process replacements. A stale library generation rejects replacement; no automatic conflict merge,
retry, profile switch, capture change, or permission restoration occurs.

The notebook controller owns a separate loaded library generation. It never
installs asynchronous results into the Analyst editor or changes its drafts.
An Analyst save based on an older generation conflicts rather than overwriting
new notebook data. A changed/deleted file under the same numeric ID is likewise
protected by the generation and selected file owner. Cancellation retires UI
ownership, not a committed disk write.

A save has three outcomes, each in its own words:

- **Saved**: the answer is the submitted library.
- **Not saved**: the store answered with an error, whose reason is shown. The next
  save may go out at once, except that a changed library (HTTP 409) needs a reload
  first.
- **Save could not be confirmed**: the save was cancelled, no readable answer came,
  the answer is not the submitted library, or the store says
  `command_outcome_unknown`. No other write goes out until a successful explicit
  reload.

The draft stays in every case, and a reload keeps it. It can be saved again when
the saved notebook is still the one it started from. When the reload shows that
the unconfirmed save had been stored, the notebook says so. When someone else
changed the notebook, the draft stays visible but cannot replace it. No action
executes saved code.

## Closed document

A notebook contains exactly:

- `document_kind: "reb-investigation-notebook"`
- `contract_version: 1`
- `scope: "local-analyst-library"`
- `next_pin_id`: positive safe integer, greater than every retained pin ID
- `pins`: at most 64 entries

Each pin has exactly `id`, `name`, `note`, and `reference`. IDs are unique positive
safe integers. Names are nonempty, trimmed text of at most 80 UTF-8 bytes; names
can repeat, because they are labels rather than identities. Notes contain at most
2,048 UTF-8 bytes and are explicitly marked as researcher interpretation. Control
characters other than tab, newline and carriage return, invalid Unicode and
unknown document fields are rejected. JSON input rejects duplicate object members,
including escaped duplicates. Parsing bounds are 16 levels and 25,000 values.
The serialized document is at most 32 KiB. The shared library has no file count or
size limit, and the notebook sets none for it.

A malformed or unsupported notebook is still an inert scratchpad. This view does
not overwrite or repair it. Ordinary JSON files are not adopted by filename alone;
a suffix only makes a malformed notebook discoverable with an explicit warning.
Deletion is an explicit two-step action and removes only the selected notebook
scratchpad or selected pin. It never deletes captured evidence.

## References and verification

Captured artifacts have exactly `type: "captured-artifact"`, `session`,
`artifact`, `sha256`, `bytes` and `range`. Session/artifact identifiers are nonzero
canonical decimal u64 strings. SHA-256 is 64 lowercase hex characters and original
byte size is a nonnegative safe integer. Range is null or exactly `{start,end}`:
a nonempty half-open original UTF-8 byte interval within the original size.
Only ranges already revealed through the verified JavaScript Facts reader can be
created by the UI. Pin opening uses the same guarded Sources adapter and the
existing original-byte verification. It never treats pretty/derived offsets as
original offsets. Artifacts whose ID is reused across sessions remain ambiguous
because the current Sources selector is artifact-ID based. Uniqueness checks
cover the whole loaded artifact catalog.

Native events have exactly `type: "captured-event"`, `session`, `process`,
`sequence` and `fingerprint`. Session/sequence are nonzero canonical decimal u64
strings; process is a nonzero decimal u32 string. Only existing admitted protocol
2/3 non-gap observations can be pinned. The full event's supported fields must
be present with their existing types; unknown extension keys are rejected rather
than ignored. Protocol 3 records keep `scheme_class` and `loader_kind`, which are
stored fields. The fields the backend decodes from a record's own payload and sends
beside it (`wasm_observation`, `wasm_overflow`, `js_invocation`, `compiled_script`,
`broker_refusal` and `debugger_observation`, [local HTTP API](http-api.md)) are not
in the stored record, so they are left out of its fingerprint. Fingerprints include
the original payload, flags, outcome, timing, context, relationship and other
admitted fields, but persist only the digest.

The fingerprint is SHA-256 of UTF-8 bytes of the domain
`REB\0notebook-event\0v1\0` followed by compact `JSON.stringify` of the full
supported event object with keys sorted lexicographically. All supported fields
are scalar strings, safe integers or booleans under the existing event validator.
Optional context fields remain optional and their absence affects the digest;
no values or strings are normalized. The canonical event is bounded to 4 KiB.
This profile is not the evidence-package semantic identity profile and makes no
authenticity or complete-capture claim.

Duplicate scoped event IDs fail before digest matching, even if one duplicate
has matching bytes. Replacements during SHA-256 work, between the promise result
and its receiver, and before navigation are rechecked against the same complete
canonical record. Verification tokens are ephemeral. The notebook stores no event
payload, URL, request header/body, source text, console output, result, cookie,
credential, profile, capture setting or permission. Default names contain only
artifact/event IDs. User-entered names and notes may themselves contain private
information; nothing is exported or uploaded automatically.

The reader resolves exact identities only. An event is looked for in the newest
window first and, when that does not hold it, in the stored session with one
`GET /api/events` read filtered by `session_id`, `process_id` and
`sequence_number`, forward to the end of the store. A record is called missing
only after that read finished; a read that failed is reported as unreadable, not
as absence. Where no backend serves the window, only the newest window is
checked and the message says so. Missing, changed, ambiguous and unsupported
references stay visible and never substitute a URL, filename, neighbor, new
session or live request. Reopening an event preserves the current Evidence
filters and shows out-of-filter detail explicitly. A saved event has no saved
request association: displayed request relationships refer to the current
retained context and retain their existing correlation limitations. An older
event opens in the range of records that holds it. No website refetch, analysis
or runtime action is added.

## Transport and UI ownership

GET and POST reuse `/api/local-analyst` and `/api/local-analyst/actions`. Answers
are read whole, whatever their size, and have no deadline: a save waits while a long
analysis holds the backend's readers. **Cancel operation** ends the wait at once,
also while an answer stalls. Save receipts must
match the submitted generation, complete file projections and folder metadata;
object-key ordering is not semantic identity. A late result cannot replace a
newer operation or steal its focus. Escape closes the modal, keeps unsaved notes
in its owner, and does not reach Sources/debugger/Console shortcuts. Explicit
Cancel edits discards only the current local editor draft.

## Acceptance

`checkNotebookCore` in `tools/check-investigation-notebook.mjs` runs through the
existing `make lint` JavaScript gate. It covers closed schemas, exact limits,
full-event fingerprints, protocol 3 and derived fields, records read from the
store, cross-session ambiguity, asynchronous replacement,
non-executable files, unrelated library preservation, a library above 1 MiB,
corrupt data, receipt identity, refused and unconfirmed saves, and drafts kept
across a reload.

The existing `--investigation-ui-browser` mode additionally runs real pointer,
keyboard and reload workflows through the complete product host, with a clearly
synthetic bounded HTTP library. It checks wide/760/360 layouts, original-range
reopen, event/source replacement, eviction, duplicate labels/IDs, interrupted
storage, draft retention and modal shortcut isolation. It records screenshots and
structured notebook receipts under the existing investigation UI artifact. This
fixture does not establish Rust disk persistence or native WebKit acceptance.
The unchanged actual library store has separate Rust/HTTP persistence tests.
`node tools/check-investigation-notebook.mjs --persistence /path/to/origin-trace-backend`
exercises the actual local route, user-only file permissions, process restart and
stale-generation refusal using a temporary synthetic library.
New JS assets are included in Rust serving, native scheme routing and package
copy lists; macOS app-build/signing/runtime acceptance remains a separate gate.
