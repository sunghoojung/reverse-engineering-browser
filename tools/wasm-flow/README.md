# Wasm flow model

An executable specification of the Wasm part of the
[native recording stream](../../protocol/native-recording-stream-v1.md), and the
checker that the V8 patch `0030` is held to.

| File | Role |
| --- | --- |
| `wasmmod.py` | Builds and parses a small Wasm subset: i32, one memory, one table, `block`, `loop`, `if`, `br*`, calls, tail calls, `try_table`, `throw`. |
| `stream.py` | Writes the stream words exactly as `RebRecorder` does, and reads them back. |
| `executor.py` | Runs real module bytes with values and writes the stream at the places the V8 hooks write it. Its instruction list is the truth. |
| `decoder.py` | Rebuilds the executed instruction list from stream words alone: module bytes from `wasm_module_bytes` blobs (SHA-256 checked), imports from `wasm_instance`. It never evaluates a value. |
| `cases.py` | Hand cases, and the ablations: remove one element of the stream and two different executions leave the same words. |
| `fuzz.py` | Random worlds with two modules, several instances, hosts that re-enter, throw and change what the code branches on. |
| `golden.py` | The vectors of the V8 cctests: runs named scenarios (one per emission site, wide `br_table`, word boundaries, landing widths, stack overflow, an overhead loop, and random worlds) through the executor and the decoder, and writes the C++ header `test/cctest/wasm/test-reb-wasm-flow-data.h` that holds the module bytes, the host tape and the expected items. Scenarios that the Python subset cannot express (legacy exceptions, `call_ref`, `br_on_null`, `br_on_cast`, multi-value) carry hand-derived items instead. |
| `check.py` | The entry point. It also regenerates the golden header and compares it with the copy inside the `0030` patch, so the vectors cannot drift from what CI runs. |

`make wasm-flow-check` runs the short form (300 worlds, seed 0, then the golden
scenarios; about 10 seconds).
A long run: `python3 tools/wasm-flow/check.py --cases 30000 --seed 1000`. It
prints the stream bytes per executed instruction; nothing asserts that number.

The decoder reads a stream that holds Wasm records only. A stream that mixes in
JavaScript decisions needs the JavaScript decoder too, because both share the
branch words.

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
