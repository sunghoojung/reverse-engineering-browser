# WASM Laboratory: module diff v1

Sites rotate their WebAssembly builds. **Compare with**, in the Sources **More**
menu of a captured WebAssembly module, matches that module's functions (A,
the build already understood) with those of another captured module (B) and
shows the match table in place of the code view.

Each row has a status (**Changed**, **Added**, **Removed**, **Ambiguous**,
**Renumbered** or **Identical**, and **Unclassified** when a limit stopped
matching), each side's function name and index, the match method and a
score. Each member of a tie is its own **Ambiguous** row with the tie's size.
Filters narrow the table by status, with **Unchanged** for the last two;
**Show more rows** pages it. Every
function opens in **Graph** on its own module, and Back returns to the
comparison's module.

Matching runs from strongest to weakest evidence: import names, identical
bytes of one signature, a normalized body that ignores call targets,
renumbered locals and globals and moved static data, export names, the name
section, the call graph, and finally structural similarity. Two equally good candidates stay
**Ambiguous**; nothing is paired by guess. Structural similarity stops after a
fixed number of comparisons and leaves the rest **Unclassified**; modules of any
size are compared with no deadline. **Renumbered** means the bodies
differ only by renumbering and relocation as far as the contract can tell.
Neither **Renumbered** nor **Identical** can tell apart two globals of the
same type, and both compare where static data sits rather than its bytes, so
data inserted inside a segment marks the later readers **Changed**. The comparison is static, reads
only verified captured bytes, never runs either module, and shows no
instruction text. Fingerprints, bounds and statuses are defined by the
[versioned contract](../../protocol/wasm-module-diff-v1.md); agents use
`get_wasm_module_diff` (recipe 30 in the
[agent cookbook](../development/agent-cookbook.md)).

**Carry annotations…** copies your names and comments from A to B across
matched rows, after a preview, and never replaces what B already has. Agents
use `carry_wasm_annotations`
([Wasm annotations v1](../../protocol/wasm-annotations-v1.md)).

Remaining work: using the fingerprints as library signatures.
