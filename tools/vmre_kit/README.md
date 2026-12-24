# vmre: a short path through a virtual machine in a page

`tools/vmre.py` goes from "this page runs an interpreter" to "here are its
handlers and its program" with a few commands and no code of your own, over the
same `reb-api mcp` an agent uses. The interpreter may be written in JavaScript
or compiled to Wasm. It is for pages you own or are authorized to take apart.

```sh
FILE=<session folder>/research-ui.endpoint
python3 tools/vmre.py scan     --endpoint-file "$FILE" --permission full   # which code interprets
python3 tools/vmre.py handlers --endpoint-file "$FILE" --permission full   # what each opcode does
python3 tools/vmre.py program  --endpoint-file "$FILE" --permission full   # what the page's program is
python3 tools/vmre.py trace    --endpoint-file "$FILE" --permission full   # every step in order
```

The session may be running or finished. A finished one has no endpoint file until
`python3 tools/open-session.py <session folder>` puts it back; leave that running.

Do them in this order. All but `scan` take the first interpreter that `scan`
lists, or the one you name: `--function js:57 --at 222` for JavaScript,
`--function 575 --at 179936` for Wasm. The best session to start from is one with
a complete recording
([cookbook recipe 34](../../docs/development/agent-cookbook.md#34-record-a-page-completely-experiment)):
it holds every choice of every interpreter, whatever the source looks like.

| Verb | Gives | Operations it stands on |
| --- | --- | --- |
| `scan` | Requests that send data, WebSockets with their first messages, the code they came from, the likeliest interpreters, what built a Wasm one, and what to run next | `get_requests`, `get_request_stack`, `get_websocket_messages`, `get_recording_dispatchers`, samples from `get_events` |
| `handlers` | One row for each handler: the numbers that select it, where its code stands, how often it ran or that it never did. A file has the code of all of them, then of the functions they call, each with the handlers that call it | `get_artifact_text`, `inspect_wasm`, `get_wasm_pseudocode`, `get_recording_functions` |
| `program` | The guest program: position, opcode, handler, operands, jumps, how often each instruction ran and which never did. Then every other saved buffer | `get_recording_dispatchers`, `get_recording_site_executions`, `get_artifact_text` |
| `trace` | The slot or opcode and the handler of every choice, one a line, in a file; both numbers where they differ | the same, or samples from `get_events` |
| `rerun` | The program of a Wasm machine that decrypts it as it runs. Runs the captured module offline, so it needs `full` and `--confirm-offline-execution` | `run_wasm_function` with `observe` |
| `recipe` | The `guest_adapter` file with which the next session saves the program's bytes, for one shape of Wasm machine | `get_wasm_pseudocode` |
| `inputs` | Browser properties the page reads, from before its first script, with how often and what they gave. Reloads the page and runs code in it, so it needs `full`, `--confirm-page-code` and a session that is still running | `native_console_action`, `get_native_console_document_start`, `get_events` |
| `builds` | Which modules are builds of one another, and which names would move. `--carry` copies them | `get_wasm_module_diff`, `wasm_annotation_action` |

## Exit status

| Status | Means |
| --- | --- |
| 0 | The answer is whole |
| 3 | Something is missing. Each `NOT READ:` line says what and why |
| 1 | The verb has no answer. The message says what to do |
| 2 | It could not start |

A count or an order is called whole only when the recording, or the sampler's own
numbering, proves that nothing was lost. `never chosen` is said only then;
otherwise it is `not sampled` or `not seen so far`.

A step may be there without saying which `case` it ran: V8 keeps no source
position for some code, or a sample says that the value was a string and not
which. Such a step is counted for no case. The kit says how many there are and
why, and calls every case it has no step of `not known to be chosen`.

## How to read `program`

```text
the program is the 38 numbers at line 1 column 14 of script artifact 1
  steps 1 to 42 of 42 stand at 25 instructions; they foretell the order by 53 bits, where a chance fit stays under 32
  which number selects which handler is what the code says
  a jump goes to the operand itself
  never chosen: 35-36
      12     3  js:2  4  x1
      14     5  js:3  x4
      15     8  js:5  3  x4
      17     7  js:4  x4
      18    11  js:6  14  -> 14 or 20  x4
```

The columns are the position in the program, the opcode, the handler as
`handlers` names it, its operands, where it went when that was not the next
instruction, and how often it ran.

The numbers after the handler are its operands as that handler reads them: how
many bytes each takes and in which order comes from the readers it calls or from
its code, and a text is printed as text.

```text
       0    16  js:59  165 7  x1                       a one-byte and a four-byte number
       6     1  js:63  164 length 19 'hardwareConcurrency'  x1
     173    31  js:97  -112  -> 61  x10
```

`bytes 165 0 0 0 7` means that their widths are not known, so each number after
it is one byte, and a note above the program says so again. `perhaps 5` stands
after an instruction from which the program never went straight on, such as its
last one: its length was not seen, so the 5 may be no part of it.

A recording has the order of the handlers and no value, so it does not say where
in the program a step was. The numbers of the program are often captured too: in
a saved buffer, a number list or an encoded text of a script, a response, or a
message received over a WebSocket. The kit lays the order over each of them and
keeps the one walk that gives it. It says how strong that is in bits, and a fit that chance could explain is no answer.
Everything that follows comes from the fit: how long instructions are, what a
jump adds or XORs to its operand, and which numbers select which handler where
the source hides them.

- `a jump goes to` stands only where the walk shows a jump: an instruction from
  which the program went on at a place that no length explains, or one whose
  operand names the next place and that passed whole instructions on the way. One
  that always goes on a few numbers later is an instruction of that length.
- Steps before the program are another program that ran first, such as the setup
  of a library. They are named, and their order is above.
- `never chosen` instructions are decoded from the lengths seen elsewhere. Other
  input would run them.
- Bytes of the buffer outside the listed instructions are in the file. Constants
  and names often stand there. So may code after the last instruction that ran:
  nothing says where a program ends.

## What it looks for

- **JavaScript.** Functions in a table or an object, closures handed to the
  dispatcher, a `switch`, or a ladder of `if`s. The recording says which ran; the
  script's text says which number selects each and which others exist. Without a
  recording it reads `js_dispatch_observation` records of sites that were armed
  before the session ([contract](../../protocol/native-js-dispatch-v1.md)).
  A value that no `case` takes runs the `default`, or goes on after the `switch`:
  that is a row of its own, `no case`. A `case` that does nothing goes on at the
  same place, so its row reads "`case 3` or no case". A label that is worked out
  when the `switch` runs, as `case name('0x1'):`, is shown as the source has it:
  the recording says which `case` ran, not what the label came to.
- **Wasm.** Functions in a table behind a `call_indirect`, or the arms of a
  `br_table` with the code of each, shared code included. When the number comes
  out of a byte, some bits of a word, or a table in the module's data, the
  row has both the slot and the opcode, and `program` splits a word into the bit
  fields its handler takes.

`scan` puts what only looks like an interpreter last and says why: a place that
calls into Wasm, or the switch with which V8 resumes an async function.

A session recorded light has no steps. Where it has a
[replay](../../docs/product/replay-tool-v1.md), the kit reads the steps of that
replay, the one with the best verdict, and says which it was. Only one that
`matched` makes an order whole.

## When something is missing

| It says | Do |
| --- | --- |
| `they were recorded light` | Replay the session with `tools/replay-recording.py`, then run it again |
| `there is nothing to judge by` | Record the page completely, or arm the JavaScript sites that `scan` names |
| `the index is still being built` | Run it again. It waits `--wait` seconds, 900 unless you say otherwise |
| `sampling left records out`, `N records lost` | Record completely. Samples cannot prove an order whole |
| `This is one part of a switch` | The bytecode did not say how its tests follow each other. Read the other parts too: the message of the stream names where they stand |
| `no captured numbers were there to try` | The numbers are made at run time, or were not saved. For Wasm see `recipe`; for JavaScript read in `handlers` where the program variable is filled |
| `the order takes only N different steps` | The program is too short to prove which numbers it came from. The candidates are listed: compare them by eye |
| `its handlers choose the next one themselves` | The machine has no one dispatcher. Read each place it names |
| `the machine makes each word as it runs` | Use `rerun` |
| `this permission level ...` | Ask for that level, or go on without |

**`rerun`** runs the module once more in the backend's interpreter, with every
import stubbed and no page, network or clock. Give it what the page put in the
module's memory, as the page's script says:

```sh
python3 tools/vmre.py rerun --endpoint-file "$FILE" --permission full --confirm-offline-execution \
  --words 4096=25:1:18 --write 128=9 --text 256=hello
```

`--words ADDRESS=ARTIFACT:LINE:COLUMN` takes a list of numbers from a script, 4
bytes each, and `--bytes` one byte each or a saved buffer; `program` prints the
lists there are. `--write` is one 4-byte number and `--text` a text. `--call` and
`--arg i32:5` name the function and its arguments, and `--import env.now=5` what
an import returns. It compares the run with the recorded order, or with samples
none of which is missing, so it can say whether these inputs are the page's. With another input it shows branches the
page never took. It knows one shape: a counter and a last-read word at fixed
places in memory. For another shape name the places yourself with `observe`
([contract](../../protocol/wasm-run-v1.md#observed-instructions)).

## Rules

**Permission.** The default is `read-only`. The kit never asks for more than you
gave it. `trace` is whole at every level; `handlers` has no code and `program` no
operands below `full`. Full access prints or writes captured content, so an agent
that runs it sends that content to its model provider.

**Scope.** A session with requests to any machine but this one is refused until
each host is named with `--authorized HOST`. That is your statement that you may
read it. It is not authorization by itself. `inputs` also checks the open page's own
address: before it runs anything there, and again after the reload. A page that moved
to a host you did not name is left alone.

**Output.** Each verb prints a short answer and names the file with the whole one,
under `build/vmre` unless you pass `--out`. When a list is cut it says by how
much: `--rows`, `--characters`, `--steps` and `--requests` give more.

**Limits.** `recipe` knows one shape: a `br_table` on one byte, at a counter kept
in the function's frame. It assumes that the program's length is the field after
its address, and says so. `--opcodes` takes a header of
`DEF(name, size, pops, pushes, format)` lines, as QuickJS has; the kit ships none.
A handler's word is yours to find: the kit shows its code and never guesses what
it is for. To look at the page itself use `get_browser_snapshot` and
`get_browser_screenshot` on the connection that started the session.

It needs Python 3.9 or newer. `make agent-swarm-check` runs the kit on owned machines.
