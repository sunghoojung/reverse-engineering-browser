# WASM Laboratory: function names v1

A disassembler's core habit is that a rename sticks: name `func 1337`
`encode_payload` once and every view shows it. Origin Trace now does this for
captured WebAssembly.

- **Rename** a function from Sources **Inspect** (the pencil on its row), the
  **Graph** (toolbar **Rename**, or F2 on the graph or a highlighted row of the
  **Functions** list) or a **Flow** graph Wasm card (**Rename** in Details, or
  F2). F2 on a call row renames the callee. Enter saves, Escape cancels and an
  empty name clears it, as for every [evidence name](evidence-names-v1.md).
- **See** the name, in the researcher-name italic, beside the captured identity
  in the decoded listing (headers and call targets), the Graph title, the
  function list (whose filter matches names), Flow cards and Details, Traffic
  **Initiator** frames and cross-reference rows. `func N`, import, export and
  name-section names stay visible; a name never replaces them.
- **Agents** see the same names, with no UI, as `analyst_name` in every Wasm
  read, and set or clear one with `analyst_action` `set_wasm_function_name` at
  Ask for actions. Several agents can name different functions of one module at
  the same time without conflicts, thousands of them, or save up to 1,000 names
  and comments in one `wasm_annotation_action`.
- **Comments** on a function or one instruction are written by agents the same
  way. The **Readable** view shows a function's comment below its title and an
  instruction's after the line that folds it. Editing comments in the UI is not
  in this version.
- **Another build**: `carry_wasm_annotations` copies names and comments over the
  functions a [module diff](wasm-module-diff-v1.md) matched, never over an
  existing one, and reports what it left behind. The UI does not offer it yet.

A name is keyed by the module's SHA-256 and the function index (imports
included), so it follows identical bytes across sessions; other bytes at the
same URL are a different module. Names and comments are interpretation, not
evidence: they live in local files beside the Analyst library, never change
captured data, and reach a connected agent's model provider at every permission
level, so they must never hold a captured value. The versioned contracts own
[the key, the read joins and the helpers](../../protocol/wasm-function-names-v1.md)
and [the store, comments and carrying](../../protocol/wasm-annotations-v1.md).

Not in this version: names in the command palette, and local variable or global
names. Comment editing and a carry control in the UI are
[issue #653](https://github.com/sunghoojung/reverse-engineering-browser/issues/653).
