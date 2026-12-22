# Reverse Engineering Browser: Feature Catalog

## Product promise

Reverse Engineering Browser is a Brave-based research browser for authorized website analysis. It helps a human researcher or an AI agent answer four questions:

Authorization, capture, and privacy rules are defined in
[`SAFETY.md`](../../SAFETY.md); this catalog describes product capabilities.

1. What code and WebAssembly did this site run?
2. What browser signals and data did it access?
3. Where did a value come from, how did it change, and where did it go?
4. How can I reproduce and test a hypothesis without altering the live session?

## Browse and capture

- Browse with normal Brave behavior and an isolated research session.
- Create scoped sessions with allowed origins, probe categories, sensitivity rules, rate limits, and expiration.
- Capture browser events without JavaScript wrappers in the page environment.
- Handle top-level pages, frames, OOPIFs, workers, and relevant browser services.
- Stream live evidence to a research UI, CLI, or authorized agent.
- Save, export, compare, or discard local captures.
- Keep capture defaults, data sharing and the browser profile in one native
  Settings window, with an explicit precedence: an environment variable for
  its app run, then the start panel's choice for its session, then the saved
  setting, then the default. Data sharing is off by default and is the only
  way captured evidence reaches the in-app agent's model provider; `reb-api
  mcp` clients keep their own per-connection flags. Shields' filter lists follow
  none of these: they are off unless the start of one session turns them on (New
  Live Session, `shields_lists` or `REB_BRAVE_COMPONENTS` for `make live`), and
  the session header shows [which ones Brave loaded](../development/brave-filter-lists.md).

## Artifact explorer

- Catalog external scripts, inline scripts, worker scripts, modules, source maps, and WebAssembly modules.
- Preserve original bytes, content hashes, URLs, initiators, load times, frames, workers, and execution contexts.
- Search source, strings, imports, exports, and observed execution.
- Track dynamically created code, including blob URLs, data URLs, dynamic imports, worker code, runtime-generated JavaScript, and WASM built from runtime bytes.
- Trace generated code back to the artifact or event that created it.

## Code and WebAssembly analysis

- Show the original source next to a readable derived representation.
- Classify code as readable, minified, or likely obfuscated.
- Format code, use source maps, simplify safe static expressions, recover strings, and label identifiers.
- Keep a transformation log and map every readable result back to original source bytes.
- Inspect WASM imports, exports, strings, disassembly, lifecycle, traps, and JavaScript crossings.
- Analyze virtualized or bytecode-based code through bytecode traversal, opcode labeling, disassembly, and annotations.
- Treat JavaScript-hosted, WebAssembly-hosted, and mixed virtual machines as separate frontends over common evidence types.
- Distinguish interpreter, guest program, invocation, host binding, hypothesis, and coverage findings so target-specific semantics remain replaceable.
- Never overwrite source evidence or automatically execute extracted code.

## Behavior and browser signals

- Observe navigation, storage, permissions, navigator properties, canvas, WebGL, Web Audio, GPU activity, and scoped network metadata.
- Record which script, frame, worker, or WASM module accessed a browser capability.
- Connect browser API results to later transformations and outgoing requests.
- Apply the capture and redaction policy in [`SAFETY.md`](../../SAFETY.md).

## Value tracing and correlation

- Select a value from a request, API event, JavaScript object, or WASM boundary.
- Trace its creation, transformations, serialization, and destination.
- Label each conclusion as exact, inferred, or heuristic.
- Search by exact value, pattern, object shape, and structural similarity.
- Preserve causality across promises, microtasks, timers, events, message channels, workers, and frames.
- Reveal unknown or ambiguous links instead of pretending they are known.
- Compare two authorized runs to explain behavioral differences.

## Research workspace

- Build explicit local decoder chains over byte-safe Base64, hex, URL,
  compression, Base36, HTML entity, and JSON transforms, then inspect any step
  without changing the captured source value.
- Decode compact JWTs with visible trust boundaries, explicitly verify only
  supported HMAC signatures, and evaluate claim times separately from
  signature validity.
- Organize reusable local analyst scripts and non-executable scratchpads in a
  permission-restricted folder library, then run saved scripts against a
  frozen, bounded evidence snapshot with explicit confirmation.
- Pass private per-run variables to a capability-only API, retain bounded
  text logs and results, and make cancellation, timeouts, truncation, and
  correlation IDs visible without changing captured evidence.
- Trace a selected live request backward through bounded parent, initiator,
  lifecycle, artifact, WASM, and browser-signal evidence, with explicit gaps
  and confidence labels.
- Navigate from an event to source and from source to related events.
- Use a short causal timeline instead of a raw event flood.
- Record an authorized scenario as one evidence trail: navigation, human or agent action origin, created artifacts, browser-signal access, WebAssembly activity, requests, and outcomes.
- Label interactions as human input, agent-requested action, or isolated synthetic experiment.
- Bookmark artifacts, events, source ranges, and values.
- Add annotations, hypotheses, and experiment results to an investigation.
- Create reproducible evidence bundles with browser build, configuration, artifact hashes, fixtures, and recorded outcomes.
- Let agents produce evidence-cited explanations while preserving uncertainty.

## Experiment Lab

- Create a disposable experiment from a script, function, WASM module, or captured request.
- Apply interception and automation rules to every bounded page in the disposable context or one exact page, with no silent partial coverage and no access to baseline tabs.
- Instrument bounded function entry and synchronous return points, capture local data properties without invoking accessors, and apply explicitly confirmed return replacements only in the disposable experiment.
- Author bounded browser-context recipes with private session variables, manual runs, and explicitly armed created, before-load, and after-load triggers.
- Perform static analysis without execution.
- Run selected code in a throwaway origin and profile with explicit DOM, storage, input, permission, and response fixtures.
- Replay an authorized page scenario in an isolated profile with explicit dependency stubs.
- Compare experiment behavior with the captured session.
- Keep experiments isolated per the experiment scope in [`SAFETY.md`](../../SAFETY.md).

## Safety and reliability

- Authorization, local-only operation, capture, and privacy rules are defined
  in [`SAFETY.md`](../../SAFETY.md).
- Never block the renderer for UI, storage, network delivery, or an agent.
- Measure compatibility, performance, event drops, and resource usage against the matching official Brave release. What a page can read is measured by the [parity check](../development/brave-parity.md).
- Treat observational equivalence as a measured engineering target, not an absolute guarantee.
