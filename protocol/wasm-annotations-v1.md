# Wasm annotations v1

Researcher names and comments for WebAssembly functions, at the size of a real
module and written by several agents at the same time. An annotation is
interpretation, never evidence: it sits beside the captured identity and never
replaces, hides or edits it.

[Wasm function names v1](wasm-function-names-v1.md) owns where a name appears in
the reads and the UI. This contract owns the store, the writes, the comments
and carrying annotations to another build.

## Key

An annotation is keyed by the module's SHA-256 and the function index in the
full index space, imports included. A comment on one instruction adds the
instruction's byte offset in the module, as `inspect_wasm` reports it. No key
names a session, artifact ID, URL or file name, so annotations follow identical
bytes across sessions, and other bytes at the same URL are another module.

An index or offset is not checked against the module when it is written: the
module need not be captured in this session. An annotation on an index outside
the module, or on an offset that starts no instruction, is kept and listed but
joins no row.

## Stored form

One file per module, named by its digest, in a folder beside the Analyst
library:

```text
<Analyst library file>.wasm-annotations-v1/<module sha256>.json
```

```json
{"document_kind": "reb-wasm-annotations", "contract_version": 2,
 "module_sha256": "<64 hex>", "revision": 12, "updated_at_ms": 1790000000000,
 "functions": [
   {"function": 5, "name": "encode_payload", "name_at_ms": 1790000000000,
    "comment": "Packs the header.", "comment_at_ms": 1790000000000,
    "comment_carried_from": "<64 hex>",
    "instructions": [{"offset": 4171, "comment": "the round constant",
                      "at_ms": 1790000000000}]}]}
```

- The folder is mode 0700 and each file 0600.
- The document is closed. An unknown or repeated member, a repeated function or
  offset, an entry with nothing in it, a number not written as an integer, a
  digest that is not the file's own, or text outside the rules below refuses the
  whole file. A refused file joins nothing, is reported as `malformed`, and is
  never overwritten or repaired.
- `revision` counts the module's writes.
- Each entry has a **mark**: `name_at_ms` and `comment_at_ms` on a function,
  `at_ms` on an instruction comment, say when it was last written, by the clock
  of the backend that wrote it. `name_carried_from`, `comment_carried_from` and
  `carried_from` name the module a carry copied the text from.
- **Version 1 files still load.** Version 1 had no marks. Its entries, and names
  moved from evidence names, have none until their next write: their age is
  unknown, not zero. The first write to a module saves it as version 2. A
  build that only knows version 1 reports such a file as `malformed` and leaves
  it alone.

### Why one file per module

Writers of different modules never meet, and a write reads and replaces only its
own module. One file per function would make each write smaller, but a read of a
module with 5,000 names would open 5,000 files; a log of edits would need its own
compaction and crash rules. A module's file is replaced as the Analyst library
is: exclusive lease, private temporary file, synchronization, rename, directory
synchronization. A crash leaves the old file or the new one, and at most a
private temporary file that nothing reads.

## Text

- A **name** is trimmed, single-line plain text of at most 80 characters.
- A **comment** is trimmed plain text of at most 4,096 bytes of UTF-8, about
  sixty lines of seventy characters. Line feeds and tabs are allowed, and CRLF
  is read as a line feed. Longer notes belong in an Analyst scratchpad.
- Both refuse other control characters, invisible characters and direction
  overrides, because they are shown beside captured identifiers and must not
  reorder or mimic them.
- An empty text clears the entry.

Both are returned to every connected agent at every permission level, so **never
put a captured value into one**: no token, cookie, key, header value or body
text. Cite the artifact ID and byte range, or the request ID, instead.

As a second line, a write whose text looks like a pasted credential is refused
with 400, and the answer never repeats the text. The check is **best effort**:
it reads shapes, anywhere in the text and in any letter case.

| Refused | Shape |
| --- | --- |
| JSON web token | `eyJ` that no letter or digit precedes, and 20 or more token characters in all |
| Bearer credential | `bearer`, then 20 or more characters that hold a digit, mix cases, or are letters only |
| Basic credential | `basic`, then base64 that decodes to text with a colon |
| Cookie | `Cookie` or `Set-Cookie` as a header, a JSON member or an assignment, with any cookie value of 8 or more characters |
| Authorization | `Authorization` or `Proxy-Authorization` in the same forms, with a run of 16 or more characters that holds a digit, or of 20 or more that mixes cases or is letters only |
| Encoded data | An unbroken run of more than 128 encoded characters, longer than a SHA-512 digest, which a comment may cite |

It does not catch a secret shorter than these, one made of lower-case words and
separators (which reads as an identifier), an API key, session ID or hash that
stands alone without such a label, a value of another header, or a value split
up, re-encoded or retold in words. Passing the check is not a sign that a text
is safe to save.

## Bounds

| What | Bound | Why |
| --- | --- | --- |
| Comments on one function's instructions | 256, and 40 KiB together | One function's annotations always fit one MCP result of 131,072 bytes |
| One module | 16 MiB as JSON | A write serializes the module whole; this holds about 200,000 names, or 5,000 functions with a name and 3 KiB of comments each |
| Annotated modules | 256 | The module list is one answer below the MCP inline limit |
| Entries in one bulk write | 1,000 | One request body of at most 32 MiB |

A write that would pass a bound is refused and named, and nothing is cut. The
16 MiB count the text as JSON holds it, where a quote, a backslash or a line
break takes two bytes, so a text of the same or a shorter length can be refused
when it needs more of them. A module whose last annotation was cleared does not
count as annotated.

## Writing

`analyst_action` `set_wasm_function_name` sets, replaces or clears one name.
`wasm_annotation_action` (`POST /api/wasm/annotations/actions`) has two actions.
All need `--allow-effects` (level A). None changes captured evidence.

### One write changes one entry

An entry is a function's name, a function's comment, or the comment on one
instruction. `expected_name` and `expected_comment` are what the writer last
read there, or `null` for nothing. When one is given and the saved text differs,
that entry is not written. A write never conflicts with a write to another
entry. Without an expected value the write is unconditional. Saving the text
that is already there is `unchanged`, never a conflict, so a write whose answer
was lost can be sent again.

A write that saves sets the entry's time and drops its carried mark. An
`unchanged` one does neither, so sending a claim again does not make it young.
Clearing an entry removes its mark.

Writes to one module take turns. Inside one backend, whoever holds the turn
saves every write waiting for it in one file replacement. Several backends over
one library take turns on the file's lease. A write waits up to 10 seconds for
another process, then fails with 503 (`timeout`) having decided and saved
nothing. Nothing is retried after a decision.

### `set_wasm_annotations`

```json
{"action": "set_wasm_annotations", "sha256": "<module sha256>", "entries": [
  {"function": 5, "name": "encode_payload", "expected_name": null,
   "comment": "Packs the header.", "expected_comment": null},
  {"function": 5, "offset": 4171, "comment": "the round constant"}]}
```

- A **malformed request saves nothing**: an unknown field, text the rules or the
  captured-value check refuse, or an entry given twice fails with 400 and names
  its position.
- Otherwise **each entry has its own result**. Entries that conflict or pass a
  bound are listed in `not_saved`, a conflict with the text saved now, and all
  the others are saved together in one file replacement.

Entries are separate rather than all-or-nothing because the writers are agents
reporting many independent findings. If one function was named by someone else
meanwhile, refusing the whole report would discard hundreds of findings nobody
disputes, and the writer would have to resend them. The result says exactly
which entries to read again.

The result is `wasm-annotation-result-v1`: `saved`, `unchanged`, `conflicts` and
`refused` cover every entry; `not_saved` lists at most 200 and
`not_saved_omitted` counts the rest. Current text past 48 KiB is replaced by
`current_omitted`.

### `carry_wasm_annotations`

Copies annotations from module A (`artifact_id`) to another build B
(`compare_artifact_id`) over the functions
[`get_wasm_module_diff`](wasm-module-diff-v1.md) matched. A match is a
hypothesis, so this is an explicit action and never happens on a read.

- `methods` names the match methods to trust. The default is `identical`,
  `normalized`, `import_name`, `export_name` and `name`. `call_graph` and
  `structural` matches rank candidates and do not identify a function, so they
  are skipped as `weak_match` unless named.
- **Nothing B already has is replaced.** An entry with the same text counts as
  `already_the_same` and keeps B's mark.
- Each copied entry is marked as carried from A and dated now, so B shows which
  of its text nobody has written there yet.
- A comment on an instruction moves by the instruction's position in the body,
  and only when both bodies are the same operators in the same order.
- `dry_run: true` reports the same counts and writes nothing.
- When a module's file cannot be read the call fails with 409 instead of
  reporting nothing to copy. `names_document` is present when the older
  evidence-names document cannot be read, so names saved there may be missing.
- The comparison takes one of the backend's reader permits, as
  `get_wasm_module_diff` does.

The result is `wasm-annotation-carry-v1`: `copied` by kind, and `skipped`
entries by reason.

| Reason | Meaning |
| --- | --- |
| `weak_match` | Matched by a method the request does not trust |
| `ambiguous` | Several functions of B match equally |
| `not_compared` | The comparison stopped at a limit before this function |
| `no_match` | B has no such function |
| `already_named`, `already_commented` | B has other text there |
| `instructions_differ` | The body changed, so the instruction has no sure place |
| `not_an_instruction` | The comment's offset starts no instruction in A |
| `limit` | A bound above |

`skipped_functions` lists at most 200 functions with their reasons, the matched
function and the method.

## Reading

`get_wasm_annotations` (`GET /api/wasm/annotations`):

- `artifact_id` or `sha256` reads one module in function order. `filter` is
  `annotated` (default), `named`, `unnamed` or `commented`; `total` counts what
  it admits. With `artifact_id` each row adds the body's byte range and
  `module_name`, the name the module itself supplies. `unnamed` lists the
  module's defined functions without a researcher name, so it needs
  `artifact_id`: it is how an orchestrator splits the work that is left.
- `limit` is 1 to 1,000 (default 200). A page also stops at 116 KiB, and always
  holds at least one function whole. Pass `next_after` as `after` for the next.
- `comments=0` leaves the comment text out, and the marks of comments with it.
- Beside each text a row has its mark, when there is one:
  `name_updated_at_ms`, `name_carried_from`, `comment_updated_at_ms`,
  `comment_carried_from`, and on each of `instructions` `updated_at_ms` and
  `carried_from`. `read_at_ms` is the backend's clock at the read, so
  `read_at_ms` minus a time is the entry's age. It is left out of the ETag.
- A row that would pass the page bound through instruction marks alone keeps
  its text, drops those marks and says `instruction_marks_omitted`.
- With neither ID it lists the annotated modules, each with its counts and a
  `tag` that changes whenever its annotations may have.

Every answer has an ETag and answers `If-None-Match` with 304 while unchanged.

The Wasm reads join the same store:

- names: the table in [Wasm function names v1](wasm-function-names-v1.md);
- comments: `analyst_comment` on the `function`, `import`, `declaration` and
  `instruction` rows of `inspect_wasm`, and `analyst_comments` in
  `get_wasm_function_graph` and `get_wasm_pseudocode`: the function's own
  `analyst_comment`, its `instructions` with their `offset`, and
  `omitted_instructions` for those past 24 KiB.

A read keeps the parsed files and lists the folder with one `stat` per file, so
an unchanged store is never read again. A file that could not be opened or read
is reported as `malformed` for that answer only, and the next read tries again.

The open UI asks for the module list on its 2 s tick with the last ETag and
reads only the modules whose `tag` changed, so a name an agent saves appears in
an open window within one tick.

The UI also reads the comments (`filter=commented`) of the modules it has on
screen, again when their `tag` changes. It writes one comment at a time with
`expected_comment`, and runs `carry_wasm_annotations` as a dry run before a
person may confirm it.

A module that becomes `malformed` keeps the names the UI last read, and the
notice bar says that its file cannot be read and that new names are refused.
Once the module is `ready` its names are read again, and the notice says so.

## Names saved before this store

Earlier versions kept Wasm names in the
[evidence names](../docs/product/evidence-names-v1.md) document of the Analyst
library. Version 1 of that document never held any and is unchanged. Version 2
names are **moved without loss**:

- Until they move, every read shows them where the store has no name.
- The first annotation write moves every Wasm name into the module files, then
  removes `wasm_modules` from the document, which becomes version 1 again. The
  other names in it stay.
- The module files are written first. A crash in between leaves names in both
  places, the store's is shown, and the next write finishes.
- A name an earlier build saves later moves with the next write. If the store
  has another name for that function, the store's is shown and the older one is
  left where it is; neither is discarded.
- Clearing a name also removes such an older one, before the module file is
  written, so no name returns for a function whose name was cleared. The clear
  is refused while the library cannot be read.
- Several backends may move names at once. A name moves only under its module's
  lease and only while the document is still the one it was read from, and a
  clear takes the name out of the document under the same lease. A backend that
  read the document before another one's clear reads it again.
- A document that is malformed or exists more than once is left alone and no
  longer stops Wasm names from being saved. Reads then add `names_document`
  with the reason, because names may be missing.

An earlier build that opens the library after the move does not show the moved
names, because it does not read this store.

## Permission levels

Annotations are text a researcher or an agent wrote, not captured content.
Names, comments and the reads above are returned at every `reb-api mcp`
permission level; writing is level A. Without `--allow-content` a long or
many-line string of any other field is replaced, so `x-reb-mcp.researcher_text` names
`analyst_comment` and the operations that return it whole. The rule is per
operation: a captured document cannot use that member name to pass its own text.
See [SAFETY.md](../SAFETY.md).
