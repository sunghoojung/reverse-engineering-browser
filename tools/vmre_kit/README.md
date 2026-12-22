# vmre: a short path through a virtual machine in a page

`tools/vmre.py` answers the first questions about an interpreter in a captured
page with a few commands, over the same `reb-api mcp` an agent uses. It is for
pages you own or are authorized to take apart.

```sh
FILE=<session folder>/research-ui.endpoint
python3 tools/vmre.py scan    --endpoint-file "$FILE"
python3 tools/vmre.py recipe  --endpoint-file "$FILE" --permission full
python3 tools/vmre.py program --endpoint-file "$FILE" --permission full
python3 tools/vmre.py program --endpoint-file "$FILE" --permission full --function 575 --at 179936
python3 tools/vmre.py handlers --endpoint-file "$FILE" --permission full --out handlers.txt
python3 tools/vmre.py trace   --endpoint-file "$FILE" --out trace.txt
python3 tools/vmre.py inputs  --endpoint-file "$FILE" --permission full --confirm-page-code
python3 tools/vmre.py builds  --endpoint-file "$FILE" --permission auto
```

| Verb | Gives | Operations it stands on |
| --- | --- | --- |
| `scan` | Requests that send data, the code they came from, the likeliest interpreters | `get_requests`, `get_request_stack`, `get_recording_dispatchers`, dispatch samples from `get_events` |
| `recipe` | The `guest_adapter` file with which the next session saves the program's bytes | `get_wasm_pseudocode` |
| `program` | The interpreter's steps folded into loops, with saved names, and the saved bytecode | `get_recording_dispatchers`, `get_wasm_annotations`, `get_artifact_text` |
| `handlers` | Every table slot or `br_table` arm of a dispatcher in one file: function, how often it was chosen, whether it never was, and its code | `inspect_wasm`, `get_wasm_pseudocode`, `get_wasm_function_graph`, samples or `get_recording_dispatchers` |
| `trace` | Slot and function of every choice, in order, in a file | dispatch samples from `get_events`, or `get_recording_dispatchers` |
| `inputs` | Browser properties the page reads. Reloads the page and runs code in it, so it needs `full` | `native_console_action` |
| `builds` | Which modules are builds of one another, and which names would move. `--carry` copies them | `get_wasm_module_diff`, `wasm_annotation_action` |

A complete recording comes first and counts every step. Samples are used when
there is none, and the output says which it was and whether steps are missing.
Samples are of a `br_table` choosing an arm or a `call_indirect` choosing a
function. With neither a recording nor samples, `scan` judges nothing and lists
what it looked at and what the session holds that could contain an interpreter.

`scan` ranks candidates. `program` prints the ordered steps of the first, or of
`--function N [--at BYTE]`. A count covers every program that ran through the
function. The steps of a `br_table` are its raw selectors: compiled code often
subtracts the lowest case first, and `program` says what the code switches on.
It does not convert them, and where the value comes through a table in memory no
fixed offset exists.

**Handlers and order.** Both take `--function N [--at BYTE]` like `program`, print
a short summary and write the long text to `--out` (default under `build/vmre`).
Slots that share a function are one row. A handler that was not seen is `never
chosen` only when nothing is missing, otherwise `not sampled`. `trace` marks each
place where a sample was lost (a hole in the sample numbers), refused or gapped,
and its first line says whether the order is whole; an order with marks is not
the program's full path. In a `br_table`, an arm is a handler only when it calls
exactly one function, and reading the arms needs `full`.

**Permission.** The default is `read-only`. The kit never asks for more than you
gave it: each thing it could not read is a `NOT READ:` line with the reason, and
the exit status is then 3. `recipe` needs `full`, because it reads code. Full
access prints or writes captured content, so an agent that runs it sends that content to
its model provider.

**Scope.** A session with requests to any machine but this one is refused until
each host is named with `--authorized HOST`. That is your statement that you may
read it. It is not authorization by itself. `inputs` also checks the open page's own
address: before it runs anything there, and again after the reload. A page that moved
to a host you did not name is left alone.

**Lists.** `scan` reads up to 2,000 requests of each method and prints 8 rows a list. When it
leaves something out it says how much; `--requests N` and `--rows N` give more. It
also says when the recording is still being indexed, which is not the same as none.

**Limits.** `recipe` knows one shape: a `br_table` on one byte, at a counter kept
in the function's frame. It assumes that the program's length is the field after
its address, and says so. `--opcodes` takes a header of
`DEF(name, size, pops, pushes, format)` lines, as QuickJS has; the kit ships none.
To look at the page itself use `get_browser_snapshot` and `get_browser_screenshot`
on the connection that started the session.

It needs Python 3.9 or newer. `make agent-swarm-check` runs the kit on owned modules.
