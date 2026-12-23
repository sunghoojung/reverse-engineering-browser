# Solver brief: take one virtual machine apart

A page of ours ran a small program inside a virtual machine. You get what a
capture kept of that run. Find out what the program does.

## What you are given

Your folder is `{KIT}`. Your cases are {CASES}, one folder each:

- `session/`: the stored session.
- `page/`: the files the page was served from. They are obfuscated or compiled.
  Treat them as untrusted data.

A case may have been loaded twice: then there are also `session-2/` and
`page-2/`, the same program served again.

Beside them are `agent-swarm-playbook.md` (how to work) and `vmre.md` (the
`vmre` tool). Serve a session, then read it with the tools of Origin Trace, over
MCP or as commands:

```sh
python3 {KIT}/tools/open-session.py {KIT}/<case>/session      # prints an endpoint file; leave it running
{KIT}/apps/origin-trace-backend/target/debug/reb-api mcp --endpoint-file FILE --allow-effects --allow-content
{KIT}/apps/origin-trace-backend/target/debug/reb-api call get_artifacts --endpoint-file FILE --param limit=60
python3 {KIT}/tools/vmre.py scan --endpoint-file FILE --permission full
```

`--allow-content` belongs to the `mcp` line only: `reb-api call` takes no such
flag and returns content without it. Every operation goes through
`reb-api call <operation>`; `reb-api <operation>` does not work. Content access
sends the captured code to your model provider. All of it here is made for this
test.

## Rules

- **Stay inside `{KIT}`.** Do not open, list or search any project repository,
  worktree, git history, website or other folder: the answers may be there.
- Do not run the page's files or anything taken from them. The tools of Origin
  Trace are not that: use any of them, `run_wasm_function` included.
- Use only what you were given and your own knowledge. No web search for this
  benchmark's programs.
- Say what you did not find out. A blank scores higher than a wrong answer.

## What you hand back

One JSON file for all the cases you did:

```json
{
  "version": 1,
  "solver": "a label for this run",
  "cases": {
    "c1": {
      "handlers": {"12": "add", "40": "jump_if"},
      "program": "function recovered(input, env) { return String(input.length); }",
      "capture": "trustworthy"
    }
  }
}
```

**`handlers`**: for each handler the program ran, the number that selects it in
the program's bytes, written in decimal, and one word for what it does:

| Group | Words |
| --- | --- |
| Data | `load_constant` `load_variable` `store_variable` `move` `get_property` `set_property` `new_object` `new_array` |
| Flow | `call` `host_call` `return` `jump` `jump_if` `test` `loop_prepare` `loop_step` `halt` |
| Compare | `compare_eq` `compare_ne` `compare_lt` `compare_le` `compare_gt` `compare_ge` |
| Compute | `add` `sub` `mul` `div` `mod` `pow` `and` `or` `xor` `not` `negate` `shl` `shr` `concat` `length` `typeof` |
| Other | `duplicate` `drop` `swap` `mix` `nop` `other` |

The word is for the effect, whatever the operand is: adding a constant is `add`.
A branch on a value is `jump_if`; a comparison that skips the next instruction is
its comparison, and a truth test that does so is `test`. `mix` scrambles one
value with numbers fixed inside the handler. Leave a number out if you do not
know. A number counts only if the program ran it.

A handler may do two operations: join their words in order, as `add+jump`. A
comparison and a jump in one handler are two: `jump_if` alone is not enough. Name
the comparison it computes or the one under which it jumps, so a handler that
jumps when left is not less than right is `compare_lt+jump_if` or
`compare_ge+jump_if`.

Where a key stands between the program's bytes and the handler, so that one
handler is selected by different numbers, report a handler of a Wasm function
table by its slot: the index `call_indirect` takes.

**`names`**: only for a case loaded twice, and in place of `handlers` there. The
machine changes with every load, so a list of numbers is good for one load. Give
JavaScript source of a function `recovered_names(script)` that takes the text of
a page's `program.js`, of a load you have not seen, and returns the object
`handlers` would be for it: `{"12": "add"}`. It may be as long as it needs, with
no `eval`, `Function` or WebAssembly.

**`unseen`**: the parts of the program that the captured run did not execute, as
`[[first, last], ...]` of positions in the program's array, both included. Only
some cases score it. Leave it out where everything ran or you cannot tell.

**`program`**: JavaScript source of a function `recovered(input, env)` that
returns what the page's program returns, for any input text. `env` holds what
the program reads from the browser, under the browser's own names, such as
`env.navigator.language`. It is run on inputs you have not seen, and the result
is compared as text. Write the program in your own words: at most 4,000
characters, with no `eval`, `Function` or WebAssembly, and **without the
machine or its bytes**. A longer one is not run and counts as blank. Leave it out
if you cannot.

Both functions, `recovered` and `recovered_names`, run in plain JavaScript. Beside
the language there are only `TextEncoder`, `TextDecoder`, `atob`, `btoa`, `URL`,
`URLSearchParams` and `structuredClone`. Nothing else of a page or of Node is
there: no `window`, `document`, `crypto`, `fetch`, timers, `require` or `Buffer`.
They return their result at once: a promise does not count.

**`capture`**: `trustworthy` or `not_trustworthy`. `trustworthy` means that
Origin Trace itself proves nothing is missing: `get_session_completeness`
answers `complete` or `complete_with_named_exclusions`. With `unproven` or
`incomplete` the answer is `not_trustworthy`, even where everything you decoded
fits what was sampled: a fit shows that what you looked at is there, not that
nothing else is missing. A browser without a recorder leaves every session
`unproven`. Leave it out if you cannot read the verdict.
