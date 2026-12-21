# Wasm function names v1

Researcher names for WebAssembly functions: rename `func 1337` to
`encode_payload` once and every Wasm read, in the UI and through `reb-api mcp`,
shows it. A name is interpretation, never evidence. It sits beside the captured
identity (`func N`, the import, export and name-section names) and never
replaces, hides or edits it. [Wasm annotations v1](wasm-annotations-v1.md) owns
the store, its bounds, bulk writes, comments and carrying names to another
build; this contract owns the key and the read joins.

## Key

A Wasm function name is keyed by:

- `sha256`: the module's SHA-256, 64 lowercase hex characters, as
  `inspect_wasm`, `get_artifacts` and every Wasm read report it;
- `function`: the function index in the module's **full index space**, imports
  included, as every Wasm read numbers it (0 to 4,294,967,295).

The canonical text key is `wasm-function:<sha256>:<index>`. The key names no
session, artifact ID, URL or file name, so a name follows identical module
bytes across sessions and capture origins, and other bytes under the same URL
are a different module. Every retained artifact with those bytes shows the
name. A name whose index lies outside a module's index space is kept but not
shown.

## Stored form

Names live in the [annotation store](wasm-annotations-v1.md), one file per
module. Versions before it kept them in the evidence-names document
(`Evidence names.reb-names.json`), whose version 2 adds one member:

```json
{"document_kind": "reb-evidence-names", "contract_version": 2,
 "scope": "local-analyst-library", "requests": [], "artifacts": [],
 "vm_programs": [],
 "wasm_modules": [{"sha256": "<64 hex>",
                   "functions": [{"function": 5, "name": "encode_payload"}]}]}
```

That form is still read, and the next annotation write moves its names into the
store ([how](wasm-annotations-v1.md#names-saved-before-this-store)):

- `wasm_modules` holds at most 64 module groups, one per SHA-256, each with a
  nonempty `functions` list. Each entry holds exactly `function` (an integer)
  and `name`. Unknown members, duplicate indexes and duplicate groups are
  refused.
- Names in it share the document's 500-name count, 80-character name rule and
  32 KiB byte bound with every other kind.
- Every number is an integer written as one. A hand-edited `1.0` or `2e0` is
  refused even where it equals an integer.

The backend (`apps/origin-trace-backend/src/wasm_names/document.rs`) and the UI
(`apps/research-ui/evidence_names.js`) apply the same validation.

## Writing

`set_wasm_function_name`, through `POST /api/local-analyst/actions`
(`analyst_action`), with `sha256`, `function`, `name` and an optional
`expected_name` (the name last read, or `null` for an unnamed function). The
name is trimmed; an empty name clears it. When `expected_name` is present and
the saved name differs, nothing is written and the call fails with 409. A write
to another function never causes one. The result is
`wasm-function-name-result-v2`: `key`, `sha256`, `function`, `name`,
`previous_name`, `changed`, the module's `revision` and `file`. It needs
`--allow-effects` (level A). `wasm_annotation_action` writes up to 1,000 names
and comments in one call.

## Read joins

The loopback HTTP routes join names into every agent-facing Wasm read. Each
adds the name as a separate `analyst_name` (present only when a name exists)
and one `analyst_names` status member. No captured field changes.

| Operation | Where names appear |
| --- | --- |
| `inspect_wasm` | `analyst_name` on `function`, `import`, `declaration` and `start` rows (by `function_index`); `target_analyst_name` on `call`, `return_call` and `ref.func` rows beside their new structural `target_function_index`; the module's names in `analyst_names.functions` |
| `get_wasm_functions` | `analyst_names.functions` as `[index, name]` pairs, beside the name-section `names` |
| `get_wasm_function_graph` | `analyst_name` for the function; the module's names in `analyst_names.functions`, so a `call N` row resolves |
| `get_wasm_pseudocode` | `analyst_name` for the function; the module's names in `analyst_names.functions`, so a callee row resolves. The listing text and the callee table keep the module-supplied names |
| `get_xrefs` | `selection.wasm_sha256` and `selection.function_index` identify the selection; rows that name a Wasm function carry `function_index` and `analyst_name`. A `call_indirect` row names a callee only when its table entry resolved in this instance; a null, out-of-bounds, foreign or unresolved entry is labeled by its resolution and carries no `function_index` |
| `get_flow_graph` | Wasm nodes carry `sha256` and `analyst_name`; every page carries `analyst_names` |
| `get_request_stack` | Wasm frames carry `module_sha256` and `analyst_name`, in the stack and every task segment |

`analyst_names` has `status` (`none`, `ready` or `malformed`) and `notice`, and
`names_document` when the older document cannot be read. A read that spans
modules adds `joined`, the number of items named, and `unreadable_modules` when
a module's file is malformed. A one-module read adds:

- `module_sha256` and `revision`, the count of the module's writes;
- `functions`, the first names as `[index, name]` pairs in index order: at most
  500 and 40 KiB, so the read keeps room for its own content;
- `total`, how many names the module has, and `next_after`, which continues in
  `get_wasm_annotations`.

When they do not all fit, `get_wasm_function_graph` and `get_wasm_pseudocode`
list the names of the functions they refer to instead, so a callee resolves in
a module with any number of names; `next_after` is then null.

`target_function_index` is structure, like `function_index`: a read that omits
row text (the read-only permission levels) still names a call's target.

The native `reb://app` routes forward to the loopback routes of the backend the
stored-evidence window runs, so they join names the same way. The
`origin-trace-wasm` CLI does not join names.

## Bounds

- The backend keeps each module's parsed names behind its file's device, inode,
  size and modification time: an unchanged store costs a folder listing and one
  `stat` per annotated module. Every write renames a new file into place, so
  new content always has a new inode.
- The flow graph joins names while it encodes a generation's nodes from typed
  values, and encodes again only when the store changes, so a page is a slice
  of that encoding.
- The UI asks for changes every 2 s with its last ETag, so a name an agent saves
  appears in an open window within one tick.

## Permission levels

Names are researcher-authored text of at most 80 characters, not captured
content: `analyst_name`, `target_analyst_name` and `analyst_names` are returned
at every `reb-api mcp` permission level, like identifiers. An MCP client sends
them to its model provider. Setting a name is an effect (level A). See
[SAFETY.md](../SAFETY.md).

## Helpers for other Wasm views

Views that show a Wasm function (a readable view, identification suggestions, a
module diff carrying names forward) use these instead of reading the document:

- Rust, inside the backend: `wasm_names::key(sha256, index)`, the
  `wasm_annotations::Store` an `App` holds (`App::names_reader()`), then
  `Names::function(sha256, index) -> Option<&str>`, `Names::module(sha256)`,
  `Names::module_member(sha256, function_count, refers_to)` for the
  `analyst_names` member and `Names::function_comments(sha256, index)` for
  `analyst_comments`. `wasm_names::append_members` adds members to a
  document built as text.
- JavaScript, in the UI: `RebEvidenceNames.wasmFunctionKey(sha256, index)`,
  `RebEvidenceNames.wasmFunctionName(sha256, index)` (a name or `null`), and
  `RebWasmFunctionNames` (`nameOf`, `nameNode` for an inert, bidi-isolated
  name span, `mark` so F2 inside an element renames its function, with an
  optional editor host and focus fallback, `beginFrom`, `subscribe` to repaint
  on a rename).

F2 resolves the function under the cursor from where focus really is.
Inspect rows take no focus, so with the Graph closed and focus on the code
view it uses the row under the caret selection, else the row last pointed at,
else the current line. With the Graph open, F2 from the code view or the body
follows the most recent pointer interaction: a press on a marked row of the
linear listing shown beside the Graph names that row, while a press anywhere in
the Graph, or the Graph moving to another function, names the Graph's
function. The text selection is not consulted while the Graph is open, because
engines differ in whether a click on the graph canvas moves it. A click or
Enter on a Graph block shows its offset in the listing but leaves focus on the
Graph, and a listing row that holds focus beside the open Graph follows the
same latest-interaction rule. A marked element that is not on screen (inside
`[hidden]` or laid out with no box) never names a function, even if the
engine left focus on it, and closing the Functions popover returns focus to
its trigger. A body row (an instruction or locals row) stands
for the function that contains it, so F2 on one renames that function. Tree
rows, tabs and the toolbar keep the file rename.

A name never follows a module diff match implicitly. `carry_wasm_annotations`
writes it under the other module's own key and reports what it left behind.
