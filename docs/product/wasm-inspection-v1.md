# WASM Laboratory: captured module inspection v1

Sources now provides **Inspect** for captured WebAssembly artifacts. Researchers
can inspect sections, function signatures, imports, exports, memories, tables,
globals, data and custom sections, then read function disassembly with original
byte offsets. Every instruction keeps its function index, including imported
function numbering. Selecting an enabled offset returns to the original hex.
**Hex** preserves the existing evidence view; **Find** searches either view.
**Graph** draws one function at a time as basic blocks with typed edges beside
the linear view, computed when selected and labeled as declared static flow.

Inspection is an explicit static action. It uses the existing pinned
`wasmparser` dependency, verifies artifact integrity, and never executes the
module or contacts its origin. A module of any size is read a page at a time;
partial coverage, malformed input and retry behavior follow the
[versioned contract](../../protocol/wasm-inspection-v2.md).

Static inspection cannot establish what ran. Runtime dispatch records, call
stacks and the rest of the WebAssembly plan are in the
[WASM Laboratory roadmap](feature-list.md#webassembly-laboratory).
