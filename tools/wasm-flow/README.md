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
| `check.py` | The entry point. |

`make wasm-flow-check` runs the short form (300 worlds, seed 0, about 2 seconds).
A long run: `python3 tools/wasm-flow/check.py --cases 30000 --seed 1000`. It
prints the stream bytes per executed instruction; nothing asserts that number.

The decoder reads a stream that holds Wasm records only. A stream that mixes in
JavaScript decisions needs the JavaScript decoder too, because both share the
branch words.
