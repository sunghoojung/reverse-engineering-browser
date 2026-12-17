# Wasm flow model

An executable specification of the Wasm part of the
[native recording stream](../../protocol/native-recording-stream-v1.md), and the
checker that the V8 patch `0030` is held to.

| File | Role |
| --- | --- |
| `wasmmod.py` | Builds and parses a small Wasm subset: i32 and reference values (`ref.null`, `ref.func`, `ref.i31`, `ref.is_null`), one memory, one table, `block`, `loop` and `if` with reference types, `br*`, `br_on_null`, `br_on_non_null`, `br_on_cast`, `br_on_cast_fail`, calls and tail calls (`call_indirect`, `call_ref`), `try_table` with all four clause kinds, `throw`, `throw_ref`, and a start function. |
| `stream.py` | Writes the stream words exactly as `RebRecorder` does, and reads them back. |
| `executor.py` | Runs real module bytes with values and writes the stream at the places the V8 hooks write it. Its instruction list is the truth, and it keeps every `wasm_enter` caller word so that the decoder is held to them too. A `br_on_*` writes its bit from the actual outcome and never from types. It models JSPI as V8 does: one Python thread per suspendable stack, handed over by a semaphore so only one runs, a central stack for JavaScript and the embedder, a suspending import that always suspends and is refused on the central stack, promises settled by a later step, and a microtask checkpoint that a host function can run. |
| `decoder.py` | Rebuilds the executed instruction list from stream words alone: module bytes from `wasm_module_bytes` blobs (SHA-256 checked, padding checked to be zero), imports from `wasm_instance`, the Wasm coverage bit of `stream_begin`. It never evaluates a value. |
| `cases.py` | Hand cases, and the ablations: remove one element of the stream and two different executions leave the same words. |
| `fuzz.py` | Random worlds with two modules, several instances, hosts that re-enter, throw and change what the code branches on, with reference idioms (dynamic and static `br_on_*`, loops whose back edge is a static `br_on_*`, `call_ref`, `catch_ref`, `catch_all_ref`, `throw_ref`). A run must execute every reference instruction and clause kind, or `check.py` fails. |
| `golden.py` | The vectors of the V8 cctests: runs named scenarios (one per emission site, wide `br_table`, word boundaries, landing widths, stack overflow, an overhead loop, and random worlds) through the executor and the decoder, and writes the C++ header `test/cctest/wasm/test-reb-wasm-flow-data.h` that holds the module bytes, the host tape and the expected items. JSPI scenarios (`jspi_*`) use import kinds `suspending` and `promising`, the steps `callp`, `calljs` and `settle`, and the actions `suspend`, `settle` and `checkpoint`; `golden.py` documents each in its docstring. Scenarios that the Python subset cannot express (legacy exceptions and their nests, values of every width across a call, `memory.grow`, an atomic wait, multi-value, a recursion of huge frames) carry hand-derived items instead. |
| `check.py` | The entry point. It also regenerates the golden header and compares it with the copy inside the `0030` patch, so the vectors cannot drift from what CI runs. It breaks the writer in three ways the instruction sequence does not show (a wrong `wasm_enter` caller word, blob padding that is not zero, `stream_begin` without the Wasm coverage bit) and fails unless each is noticed. |

`make wasm-flow-check` runs the short form (300 worlds, seed 0, then the golden
scenarios; about 10 seconds).
A long run: `python3 tools/wasm-flow/check.py --cases 30000 --seed 1000`. It
prints the stream bytes per executed instruction; nothing asserts that number.

The decoder reads a stream that holds Wasm records only. A stream that mixes in
JavaScript decisions needs the JavaScript decoder too, because both share the
branch words. The streams that the cctests dump (`REB_WASM_FLOW_DUMP_DIR`) are of
that kind, since the isolate records JavaScript too, so this decoder does not
read them.

## What the cctests add

The model never meets V8, so the check that ties them together is
`test/cctest/wasm/test-reb-wasm-flow.cc`, which runs in the native V8 job
(`tools/check-native-v8-runtime.py`). Each test replays a golden scenario through
the real `WebAssembly` API with C++ host functions that read the same tape, and
compares the Wasm records V8 wrote with the model's items. To regenerate the header
after changing a scenario:

```sh
python3 -I tools/wasm-flow/golden.py > test/cctest/wasm/test-reb-wasm-flow-data.h
```

then export the V8 patch again. `golden.py --stats` prints instruction, decision and
record counts per scenario.

## Dumping the streams V8 wrote

With `REB_WASM_FLOW_DUMP_DIR` set to an existing folder, each scenario test also
leaves what V8 recorded there, so that another reader (the Rust recording reader)
can decode real streams. For a scenario named `<name>`:

| File | Content |
| --- | --- |
| `<name>.words` | the finished words of the isolate's stream, from `stream_begin` to `stream_end`, each as 8 bytes, least significant first. The isolate has ended its stream by then, so there is no word in progress to add |
| `<name>.module<i>.wasm` | the wire bytes of the scenario's i-th module (from 0); the stream names each module by SHA-256 and also carries its bytes as a blob. The stream names its modules in the order they first ran and the files stand in the order the scenario made them, so a reader pairs them by digest, never by index |

The module files are written before the scenario runs and the stream when the
session is torn down, after the test body, so a test that stops on a mismatch
leaves no stream. Only the scenario tests dump, among them the `jspi_*` and tail-call-to-host
scenarios; the older JSPI tests, the cross-thread tests and the measurement tests do not. A file that cannot be written stops the test. The
variable is read by the cctests only; `tools/check-native-v8-runtime.py` passes
its environment on, and nothing in CI sets it yet.
