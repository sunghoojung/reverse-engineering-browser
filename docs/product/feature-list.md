# Feature List

This is the intended product direction. The current authorization, capture,
privacy, and implementation limits are documented in
[`SAFETY.md`](../../SAFETY.md).

## Native capture

- Authorized sessions scoped by origin, tab, frame, worker, feature, sensitivity, and expiration.
- Native Blink, V8, Network Service, and optional GPU probes.
- Passive event capture without page JavaScript wrappers.
- Coverage for pages, frames, OOPIFs, workers, and service workers.
- Live evidence streaming to a local UI, CLI, or authorized agent.
- Session export, comparison, and reproducible evidence bundles.

## Fingerprint Explorer

- Canvas operation capture and visual reconstruction.
- Rendered Canvas images, readbacks, hashes, and differences between runs.
- WebGL parameters, extensions, shaders, draws, readbacks, and rendered results.
- Web Audio graph reconstruction, rendered buffers, and hashes.
- Font enumeration and measurement activity.
- Navigator, permissions, storage, media-device, WebRTC, screen, locale, and timing access.
- Attribution to the responsible script, frame, worker, or WASM module.
- Links from fingerprint results to transformations and outgoing requests.

## Artifact Explorer

- Capture external, inline, module, worker, service-worker, blob, data URL, and dynamic-import scripts.
- Capture runtime-generated code from `eval` and `Function` constructors.
- Preserve original bytes, hashes, source maps, URLs, initiators, contexts, and creation events.
- Search source, strings, imports, exports, and observed execution.
- Trace generated code back to the artifact or event that created it.
- Navigate between artifacts, events, values, requests, and experiments.

## Deobfuscation Workspace

- Classify code as readable, minified, packed, or likely obfuscated.
- Show immutable original source beside a readable derived representation.
- Format source and apply available source maps.
- Safely simplify static expressions and recover string tables.
- Detect control-flow flattening, proxy functions, packers, and anti-debugging checks.
- Detect JavaScript-hosted virtual machines and route them to the shared Virtual Machine Laboratory without classifying ordinary obfuscation as virtualization.
- Highlight fingerprinting, environment detection, encoding, cryptography, and payload construction.
- Infer descriptive identifier labels with visible confidence.
- Map every derived range back to the original bytes.
- Record every transformation without automatically executing extracted code.

## WebAssembly Laboratory

- Detect network-loaded modules and modules compiled from runtime bytes.
- Preserve module bytes, hashes, origin, creator artifact, and lifecycle events.
- Display imports, exports, types, functions, tables, memories, globals, strings, data segments, and custom sections.
- [Captured module inspection and byte-offset disassembly](./wasm-inspection-v1.md) are implemented in Sources.
- A [readable view of one function](./wasm-readable-view-v1.md) is implemented in Sources and for agents: folded expressions with every line mapped to its bytes, names only from the module, and counted raw lines for what it does not fold. Type recovery and value provenance remain planned.
- [Researcher function names](./wasm-function-names-v1.md) keyed by module SHA-256 and function index are implemented: renamed from Inspect, Graph and Flow, shown in every Wasm view and joined into every agent-facing Wasm read. [Names and comments](../../protocol/wasm-annotations-v1.md) of whole modules can be written by many agents at once and carried to another build.
- [Offline function runs](./wasm-offline-runner-v1.md) are implemented: one function of a captured module runs on an explicit confirmed request in a local interpreter with every import stubbed, under fuel, memory, table, call-depth and deadline limits, and the result is a derived experiment record.
- [Library identification](./wasm-identification-v1.md) is implemented: toolchain and runtime conclusions with their evidence offsets, well-known function label suggestions, and complete or partial crypto and encoding constant matches. Cross-module signature matching remains planned.
- [Function matching between two captured modules](./wasm-module-diff-v1.md) is implemented as **Compare with** in Sources: renumbering-tolerant fingerprints, matches with method and score, and changed, added, removed and ambiguous functions. Carrying analyst names across a match remains planned.
- Record compilation, instantiation, exported calls, imported calls, traps, and memory growth.
- Connect JavaScript-to-WASM and WASM-to-JavaScript crossings.
- Search for values moving between WASM, JavaScript, browser APIs, and network requests. [Static value flow](./wasm-value-flow-v2.md) (complete backward and forward slices with joins, memory cells, control dependence and calls entered through function summaries, paged) is implemented in Sources and for agents; cross-boundary links remain planned.
- Analyze captured modules through a bounded offline semantic provider that preserves byte offsets for every derived function, instruction, control-flow edge, call, and data reference.
- Detect WASM-hosted virtual machine candidates and route them to the shared Virtual Machine Laboratory without classifying ordinary compiled WASM as a nested VM.

## Virtual Machine Laboratory

- Analyze custom virtual machines regardless of whether their interpreter is implemented in JavaScript or WebAssembly.
- Normalize JavaScript AST and control-flow evidence and WASM instruction evidence into a shared model of dispatchers, exits, instruction pointers, stacks, registers, memory, bytecode sources, and handlers.
- Locate bytecode embedded in artifacts, fetched separately, generated at runtime, or exposed only after decoding or decryption while preserving its creator and transformation provenance.
- Detect JavaScript VM structures such as switch dispatch, function arrays, object maps, indexed bytecode reads, stack arrays, and dynamically generated handlers.
- Detect WASM VM structures such as dispatch loops, `br_table`, indirect calls, tables, advancing address locals, repeated linear-memory access, and bytecode-like regions.
- Keep interpreter, guest program, invocation, host-binding, hypothesis, and coverage evidence separate with explicit confidence.
- Observe inspector-detecting VMs through a stealth session that never enables CDP `Runtime` or `Debugger` domains; native quiet mode plus VM-category probes are the supported path, documented in [`vm-dynamic-debug-v1.md`](./vm-dynamic-debug-v1.md).
- Snapshot candidate guest bytecode after runtime decode from typed arrays into the artifact channel (`kBytecodeBuffer` / `kRuntimeTypedArray`) without wrapping page constructors.
- Build an evidence-linked opcode workspace that maps candidate opcodes to handlers, operands, state effects, atomic operations, fused superoperators, confidence, and unresolved ambiguity.
- Traverse reachable guest code recursively while reporting characterized and uncharacterized coverage.
- Confirm VM hypotheses only in an isolated Experiment session by tracing bounded opcode dispatch, handler selection, instruction-pointer movement, and selected state changes against explicit inputs.
- Support target-specific analysis packs above a stable evidence contract instead of assuming one universal VM design.
- Support content-addressed evidence, residual unknowns, agent-guided investigation, and cross-version comparison of randomized instruction sets and handler semantics.

## Value Trace

- Start from a request field, browser API result, JavaScript value, byte sequence, object shape, or WASM boundary.
- Trace backward to producers and forward to consumers.
- Show transformations, serialization, storage, and transmission.
- Preserve causality across promises, microtasks, timers, events, frames, messages, and workers.
- Search by exact value, regex, byte pattern, object shape, and structural similarity.
- Label relationships as exact, inferred, correlated, heuristic, or unknown.
- Present a short causal story instead of an unfiltered event flood.

## Network Workspace

- Request and response capture, filtering, search, highlighting, and inspection.
- [Bounded retained-content search](./traffic-content-search-v1.md) with match locations and explicit partial coverage (retired with CDP body capture).
- Optional size-limited body capture with sensitive fields redacted by default.
- Request and response editing, blocking, forwarding, dropping, and replacement.
- [Isolated HTML response preview](./html-response-preview-v1.md) over retained content (retired with CDP body capture).
- Links from network values to memory, source, fingerprints, WASM, and Value Trace.
- A [backend map](./backend-map-v1.md) is implemented as **Backend** and `get_backend_map`: an offline guess at hosting, CDN, proxy, server, framework, API layer, backend services and third-party products from headers, cookie names, hosts, paths, bodies, declared hosts, CORS names and published address ranges, with scored, cited evidence and per-host route templates.
- Editable Repeater with cancellation, history, variables, and response comparison.
- API Collection with folders, scoped variables, saved requests, and execution history.

## Memory Workspace

- Live object search by property, value, class, regex, or selected root.
- Structural-similarity search for cloned or mutated objects.
- Heap snapshot capture, search, comparison, and retaining paths.
- Inspection of hidden and otherwise unreachable references.
- Origin Trace for likely creation and mutation boundaries.
- Links from objects and snapshots to source, network, and causal events.
- Object inspection, method invocation, exposure, and patching in Experiment mode.

## Sources and Runtime Instrumentation

- Script tree organized by page, frame, worker, context, and artifact origin.
- Original source, source maps, readable derived source, search, and annotations.
- Create a hook from a selected function or source location.
- Inspect bounded local data properties, stack, source, and return values without invoking accessors.
- Conditional logging and selected-value capture.
- Step into, over, out, and across selected asynchronous continuations.
- Run explicitly confirmed phase logic and override synchronous return values only in the disposable Experiment mode.
- Follow a produced value toward likely consumers.

## Automation

- Reusable local analyst scripts that query explicitly selected, immutable
  evidence snapshots through a bounded capability API.
- A persistent user-only folder library for analyst scripts and non-executable
  JavaScript, JSON, Markdown, or plain-text scratchpads.
- Bounded browser-context recipes for explicit disposable Experiment sessions.
- Confirmed manual execution or scoped automatic execution on page creation, before load, or after load.
- Private session variables, bounded page-side helpers, text-only logs, result previews, cancellation, timeout recovery, and visible drop accounting.
- Access to selected browser, memory, instrumentation, debugger, network, and artifact capabilities.
- Private per-run variables, bounded text logs and results, cancellation,
  timeouts, visible evidence drops, and ephemeral run history.

## Experiment Lab

- Branch an immutable Baseline into a disposable experiment.
- Run one function of a captured WASM module offline against chosen inputs and test vectors ([offline function runs](./wasm-offline-runner-v1.md)).
- Patch selected values, objects, functions, browser API results, requests, or responses.
- Replay captured actions and requests with explicit fixtures.
- Use isolated profiles, credentials, cookies, storage, and permissions.
- Compare artifacts, events, values, fingerprints, network activity, and outcomes against Baseline.
- Save or discard experiments without changing the original evidence.

## Research Workspace

- Request Signal Profile for Canvas, WebGL, Web Audio, device and layout APIs,
  Permissions, Storage, WebRTC, and Runtime activity, with observed parent chains, correlated
  same-context evidence, and explicit retention coverage.
- Request-first Origin Trace over the versioned broker edge sidecar, with exact
  request-root selection, bounded traversal, explicit gaps, and supporting
  evidence rows.
- Unified investigation timeline and causal graph.
- Source-to-event and event-to-source navigation.
- [Saved evidence pins and researcher notes](../../protocol/investigation-notebook-v1.md) in the local Analyst library; structured hypotheses and evidence-backed conclusions remain planned.
- [Researcher names](evidence-names-v1.md) for exact retained requests, source artifacts and VM handlers, shown beside the raw evidence, searchable, and kept in the local Analyst library.
- Console and the persistent Local Analyst scratchpad.
- Byte viewer, decoder chains, and JWT inspection.
- Baseline, Deep Analysis, and Experiment status shown at all times.
- Global, tab, frame, worker, origin, artifact, and session scopes.
- Human, agent, and synthetic actions identified separately.
- Local capability-based API for authorized agent access.
- Browser use for agents on their own live sessions: a page snapshot with element refs, a screenshot with refs drawn, clicks and typing by ref, navigation, tabs and settle waits, each action naming where its evidence starts ([browser use](../../protocol/http-api.md#browser-use)).
