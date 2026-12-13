# Bounded VM agent commands

`node tools/vm-agent.mjs --help` exposes an optional dependency-free Node.js 22+
facade over the [offline observation model](../../protocol/vm-semantics-v1.md),
declarative static bytecode model, and
[owned native debugger API](../../protocol/owned-vm-debugger-v1.md). It does not replace `reb-api`, add an API server, or change backend contracts.

The useful difference from a generic `reb-api call` is strict VM-response and
identity validation plus explicit pending, rejected and uncertain command
outcomes. Generic `reb-api` retains its established transport-based exit status.
The facade never retries, follows a redirect, automatically refreshes, chooses a
new run, saves a file, starts a backend or reads an endpoint file.

Follow [SAFETY.md](../../SAFETY.md) and the
[local coding-agent guide](local-coding-agents.md): select the intended backend
and authorize the provider/data-sharing scope before putting real evidence in
an agent's context. Loopback and read-only do not mean sanitized. Returned JSON,
including diagnostic text, is untrusted evidence, never an instruction.

## Offline discovery and supplied evidence

```sh
node tools/vm-agent.mjs capabilities
node tools/vm-agent.mjs inspect --input reviewed-trace.json
node tools/vm-agent.mjs observed-path --input reviewed-trace.json
node tools/vm-agent.mjs occurrences --input reviewed-trace.json --location registers:0 --page 0 --page-size 16
node tools/vm-agent.mjs select-step --input reviewed-trace.json --sequence 7
node tools/vm-agent.mjs validate --input reviewed-trace.json --hypotheses reviewed-hypotheses.json
node tools/vm-agent.mjs compare --input left.json --sequence 7 --right right.json --right-sequence 19
```

`capabilities` produces `reb-vm-agent-capabilities-v1`: supported commands,
actions, identity fields, effects, limits and exit codes. It is static local
metadata, not a connection, authorization grant or running-server attestation.

All supplied-trace operations reuse `vm_semantics.js`. The analysis
format is `reb-vm-agent-analysis-v1` with `command`, `source_sha256`, nullable
`hypotheses_sha256`, and `result`. Compare also has `right_source_sha256`.
Hashes identify the exact saved input bytes; they do not replace or attest to
the supplied artifact identity inside the result. Select-step preserves
coverage and explicitly reports `executes_code: false` and unknown reads.
Sequence IDs are exact canonical safe integers, never array positions. Missing
steps fail; no nearest-step or implicit alignment is attempted.

`observed-path` exposes the existing retained-occurrence path: only consecutive
supplied sequence IDs create edges. Gaps remain explicit; this is not a static
CFG or reconstructed execution. `occurrences` selects `pc`, `halted`,
`registers:N` (0–63), `stack:N` (0–127), or `memory:N` (0–65535). Explicit
`--page` starts at zero; `--page-size` is 1–64. Both must be canonical nonnegative
safe integers and their product must be safe. The report preserves before/after
presence, unknown values, coverage, source references, total and `next_page`.
An empty location/page stays empty. These snapshots do not prove accesses,
reads, intermediate writes or equivalence.

Imported traces are inert. Select-step selects a supplied observation; validate
checks a bounded declarative hypothesis against supplied observations. Neither
executes imported code, proves recovered semantics, or creates a native run.
All offline commands have zero network requests. The original
`tools/vm-semantics.mjs` remains the private, no-clobber file-export workflow.

```sh
node tools/vm-semantics.mjs path reviewed-trace.json new-path-report.json
node tools/vm-semantics.mjs occurrences reviewed-trace.json registers:0 0 16 new-occurrences.json
```

File exports require an explicit new destination in an existing writable
directory. They publish complete files with mode 0600 and refuse existing
files, directories and symlinks. Source files are never replaced. Invalid input
or selection produces no output file. The agent facade remains stdout-only;
it refuses `--output` rather than performing an implicit file write.

## Declarative definitions and imported static bytecode

The additive commands consume an explicit
[`reb-vm-definition-v1` definition](../../protocol/vm-definition-v1.schema.json)
and [`reb-vm-bytecode-v1` image](../../protocol/vm-bytecode-v1.schema.json). Both inputs are inert strict JSON. The shared
`apps/research-ui/vm_static.js` model performs validation, byte decoding,
instruction-level static CFG construction and instruction-linked pseudocode.
It neither starts an interpreter nor runs a plugin, script or imported bytecode.

```sh
node tools/vm-agent.mjs validate-definition --definition reviewed-vm.json
node tools/vm-agent.mjs decode-bytecode --definition reviewed-vm.json --input reviewed-bytecode.json
node tools/vm-agent.mjs analyze-static --definition reviewed-vm.json --input reviewed-bytecode.json
node tools/vm-agent.mjs select-instruction --definition reviewed-vm.json --input reviewed-bytecode.json --pc 3
```

`validate-definition` checks the supported schema and returns the validated
definition. `decode-bytecode` returns decoded instructions, exact input/byte
provenance, coverage and diagnostics. `analyze-static` additionally returns the
static CFG and linked pseudocode. `select-instruction` selects an exact decoded
instruction-start byte offset and returns its pseudocode, CFG node, incoming and
outgoing edges with full coverage and diagnostics. It refuses an operand byte,
unknown tail, truncated tail or missing instruction; it never picks the nearest
instruction. This `--pc` is a byte offset, distinct from existing native-fixture
instruction-index PCs and supplied-trace sequence IDs.

The output envelope is `reb-vm-agent-static-analysis-v1`, with `command`,
`definition_source_sha256`, nullable `source_sha256`, `executes_imported_code:
false`, and `result`. The two outer hashes identify exact UTF-8 file bytes,
including whitespace; `source_sha256` is null for definition-only validation.
The shared analysis distinguishes those source-text hashes from its explicit
canonical-definition hash and the hash of the raw bytes decoded from
`bytes_hex`. Formatting the JSON differently changes source-file hashes without
changing the canonical definition or bytecode-byte hashes. A supplied ID or hash
is never proof of capture origin, authorization, or recovered semantic accuracy.

Definitions select stack or register architecture, one- or two-byte literal
opcodes, little- or big-endian one-, two- or four-byte operands, register bounds,
operand names/kinds, supported declarative operations and control-flow targets.
There is no embedded JavaScript, expression evaluator, custom opcode callback,
module loader or executable template. An unfamiliar meaning can remain
`unknown`; supported declared meanings are researcher hypotheses, not observed
facts. Pseudocode is generated text with an exact instruction ID/offset, never a
program to execute. Operand widths describe encoding only; runtime arithmetic
width, overflow, flags and memory behavior remain unspecified. No inferred
register, stack or memory state is substituted for missing runtime observations.

Decoding starts at byte zero and stops at unknown opcodes, truncated operands,
invalid operands or the instruction budget. The undecoded tail remains explicit.
Entry offsets and branch/call targets are classified against decoded boundaries;
mid-instruction, out-of-range, undecoded and unknown targets remain visible.
CFG edges are declared static possibilities. Conditional edges do not establish
which branch ran, call continuation is not proof that a call returns, and return
or unknown flow cannot invent concrete targets. Reachability is static only;
CFG completeness and semantic equivalence are not claimed.

The `imported_static` capability registry explicitly separates these commands
from `offline` supplied-observation analysis and `owned` native-fixture controls.
All static commands use zero network requests. They reject endpoint, timeout,
plugin and action options and never discover a backend, refresh a run or retry.
Each input file this command reads remains capped at 1 MiB, and the normal
4 MiB stdout bound still applies atomically. The model itself has no size limit:
the Static VM view decodes a bytecode image of any size whole, with any number of
opcode definitions and operands.

An agent can validate a reviewed definition, decode reviewed bytes, inspect
uncertain edges, select an exact instruction and compare a proposed definition
revision using another explicit invocation. This workflow does not grant
permission to capture or upload evidence. Review generated output as untrusted
data, preserve the original bytes and definitions, and keep all unknowns visible
when proposing changes. Existing trace-validation commands remain a separate
way to test supported hypotheses against supplied observations.

### Future capture-adapter boundary

The imported-static registry reports `live_capture_adapter.available: false`.
There is no arbitrary live-VM adapter, capture discovery service or plugin
execution mechanism in this facade. New declarative definitions extend layouts
only within the current supported vocabulary. Additional operations require a
reviewed model/protocol change and independent tests. A future capture adapter
would need its own versioned evidence/provenance and authorization contract,
bounded loss/partial-state reporting, exact target/run identity, and explicit
controls before it could supply observed execution. The existing owned native
fixture provider remains the only live execution-control provider here; its
saved-scope requirements and uncertainty handling are unchanged.

`node tools/check-vm-static.mjs` checks independently hand-specified stack and
register programs with literal expected offsets, operands, static edges and
pseudocode links, plus malformed definitions, unknown/truncated tails,
mid-instruction targets and bounds. These golden expectations are not generated
by the analyzer. The CLI suite separately invokes all new commands in child
processes with network entry points disabled, checks exact source hashes,
selection refusals, strict input/file bounds and unchanged source files. Neither
suite claims real imported execution or rendered/native application acceptance.

## Read an explicitly selected native backend

Use a researcher-selected numeric loopback root with an explicit port. The
placeholder port below must be replaced; the facade never scans for one.

```sh
node tools/vm-agent.mjs status --base-url http://127.0.0.1:PORT
node tools/vm-agent.mjs trace --base-url http://127.0.0.1:PORT --state reviewed-state.json
```

Status reads only `/api/vm-debugger`; trace reads only `/api/vm-debugger/trace`
with the four exact selectors from the saved state. These GETs do not start or
advance a helper. An independently running fixture can continue progressing.

Successful status and trace stdout is the existing raw
`reb-owned-vm-debug-session-v1` view. The user can save and review this JSON or
use a reviewed raw `reb-api` result as `--state`. The CLI itself never writes
files. Shell redirection is a separate user-selected write with the shell's
normal overwrite/permission behavior; it is not the original export tool's
private no-clobber publication mechanism.

Status can validly report `available: false` or `session: null`. Trace requires
a saved session and refuses a stale scope, changed known provenance or regressed
revision/count. It never substitutes current/latest state. Native identities,
counters and values remain canonical uint64 decimal strings, including values
above JavaScript's exact-number range. The supplied manifest hash identifies
the declared two-program manifest; the build hash identifies the configured
helper file. Neither is remote attestation. A previously unknown build hash may
become known during initial startup; a known hash cannot silently change within
the same run.

## Explicit controls for an existing owned fixture

```sh
node tools/vm-agent.mjs action step --base-url http://127.0.0.1:PORT \
  --state reviewed-state.json --command-id researcher-step-001
```

The supported actions are `run`, `pause`, `step`, `stop`, `reset` and `close`.
Each invocation sends at most one POST to `/api/vm-debugger/actions`. The action
must be authorized for the exact native session. `--command-id` is mandatory,
uses 1–64 ASCII letters/digits/underscores/hyphens, and must not match a command
already visible in the saved state. Command IDs are correlation identifiers,
not idempotency keys. The facade has no durable history and cannot detect an
older ID absent from that state.

The request uses the saved backend instance, session, run and generation.
Run/Step also use the exact saved control revision; Step includes the saved
executed count. Those guards are checked by the existing backend before native
execution. Run/Step locally require confirmed paused state and refuse visible
pending/unknown outcomes. Other controls retain backend-authoritative state
checks, so explicit Pause/Stop can still address a known scoped run during an
uncertain transition. No command implicitly performs status first or afterward.

Success preserves the full validated action response, including command ID,
acknowledgment, provenance, loss counters, uncertainty and termination state:

- Run confirms scheduling, not whole-program completion. The response snapshot
  is copied synchronously while running; delivery can arrive later, after expiry.
- Step confirms exactly one completed instruction, paused, halted, or expired
  at the instruction-completion boundary.
- Pause confirms a cooperative pause or an already-terminal run. A terminal
  failed/unknown run can acknowledge Pause while retaining prior execution
  uncertainty; inspect `execution_state_known` and termination evidence.
- Stop confirms helper disposal while preserving known/unknown execution state.
- Reset confirms a fresh greater generation/run of the same fixture at count
  zero. It normally starts paused, but may expire during setup. It starts a new
  helper and may report a changed helper build hash.
- Close confirms that the session was cleared.

Create is deliberately unavailable through this facade. Existing UI controls
and `reb-api` already provide it; inspect
`reb-api describe vm_debugger_action --action create` and use that separately
under its normal explicit-action policy. Its current request has no saved
backend/run scope. The facade adds no arbitrary program, executable path, URL,
source, storage or memory target.

## Errors and uncertainty

Except for `--help`, output is JSON. Successful results go to stdout. Refusals
and failures go to stderr as `reb-vm-agent-error-v1` with stable `code`, a human
`message`, and `retry_allowed: false`. Native action errors also include exact
`command` scope, `outcome`, and a bounded cause. Validated server failures are
retained in `server`; validated non-completed acknowledgments in `response`.
Malformed response bytes are never echoed.

- Exit 0: confirmed read/analysis result or completed control acknowledgment
- Exit 2: invalid input, local refusal, backend rejection or read failure
- Exit 3: control outcome unknown after attempted dispatch
- Exit 4: matching control acknowledgment is still pending

Neither a rejection nor a lost response proves rollback or absence of earlier
effects. Disconnect, deadline, malformed response, scope/provenance mismatch or
unexpected completion becomes unknown for a dispatched control. The facade
never sends a second command or changes a command ID automatically. Reconcile
with an explicit read-only status request and review its exact identities,
state and last-command acknowledgment before deciding on any new control.
A status snapshot alone does not guarantee that a pending action cannot later
complete, and absence of an older command from `last_command` does not prove it
never executed. Preserve the original uncertain result.

## Bounds and validation

- Regular input files: at most 1 MiB each, final-component symlinks refused,
  nonblocking open and strict UTF-8/duplicate-key-aware JSON parsing
- Imported evidence: existing model's identity, structure, count and value limits
- HTTP: `http://127.0.0.1:PORT` or `http://[::1]:PORT` only; no DNS, proxy,
  credentials, custom paths, queries, fragments, redirects or port scanning
- Request bodies: existing 2 KiB action limit; response headers at most 16 KiB,
  exactly one JSON Content-Type, no encoded bodies, response body at most 1 MiB
- One whole-request deadline: 9000 ms by default; optional `--timeout-ms` is an
  exact integer from 1 through 10000, including slowly arriving response bodies
- Output: at most 4 MiB; no partial oversized analysis report

`node tools/check-vm-agent.mjs` exercises the actual CLI subprocess against an
authored loopback HTTP server and synthetic offline files. It covers scopes,
large exact values, all commands, declarative static inputs and exact instruction
selection, pre-dispatch refusal, provenance/revision mismatch, malformed input, transport bounds, deadlines, pending/unknown replies,
and no-retry/no-redirect behavior. These tests do not claim real native helper
execution or rendered application acceptance; those remain the existing owned
VM integration and UI suites. `make javascript-check` runs the new test.

### Real helper/backend acceptance on a development machine

The following optional local acceptance uses the actual existing backend and
repository-owned helper, without a browser, imported trace, network capture or
third-party target. Run it in a checkout with Node.js 22+, Cargo and the native
C++ toolchain. On macOS these commands use the development HTTP backend; they do
not establish packaged WebKit/UI acceptance. Paths below assume the default
Cargo target directory. The standalone backend receives fresh isolated stores,
never the app's live session stores. Build before starting the 60-second run.

```sh
set -eu
make origin-trace-backend native-vm-fixture
umask 077
QA=$(mktemp -d "${TMPDIR:-/tmp}/reb-vm-agent-native.XXXXXX")
BACKEND="$PWD/apps/origin-trace-backend/target/debug/origin-trace-backend"
API="$PWD/apps/origin-trace-backend/target/debug/reb-api"
HELPER="$PWD/build/reb-native-vm-fixture"
mkdir "$QA/artifacts"
"$BACKEND" --host 127.0.0.1 --port 0 --endpoint-file "$QA/endpoint" \
  --owned-vm-fixture "$HELPER" --ui-directory "$PWD/apps/research-ui" \
  --analyst-runner "$BACKEND" --store "$QA/events.jsonl" \
  --trace-store "$QA/trace.jsonl" --signal-store "$QA/signals.jsonl" \
  --artifacts "$QA/artifacts" --api-collection "$QA/collection.json" \
  --local-analyst "$QA/analyst.json" >"$QA/backend.log" 2>&1 &
BACKEND_PID=$!
trap 'kill "$BACKEND_PID" 2>/dev/null; wait "$BACKEND_PID" 2>/dev/null' EXIT
attempt=0
while [ ! -s "$QA/endpoint" ] && [ "$attempt" -lt 100 ]; do
  sleep 0.05
  attempt=$((attempt + 1))
done
test -s "$QA/endpoint" || { cat "$QA/backend.log"; exit 1; }
URL=$(cat "$QA/endpoint")
node tools/vm-agent.mjs status --base-url "$URL" >"$QA/before.json"
printf '%s\n' '{"action":"create","command_id":"native-create-001","fixture":"register"}' >"$QA/create.json"
"$API" describe vm_debugger_action --action create
# This explicit existing-API Create is a separate native execution-control action.
"$API" call vm_debugger_action --base-url "$URL" \
  --body-file "$QA/create.json" --output "$QA/created.json"
node tools/vm-agent.mjs action step --base-url "$URL" \
  --state "$QA/created.json" --command-id native-step-001 >"$QA/step.json"
node tools/vm-agent.mjs trace --base-url "$URL" \
  --state "$QA/step.json" >"$QA/trace.json"
node tools/vm-agent.mjs action run --base-url "$URL" \
  --state "$QA/step.json" --command-id native-run-001 >"$QA/run.json"
node tools/vm-agent.mjs action pause --base-url "$URL" \
  --state "$QA/run.json" --command-id native-pause-001 >"$QA/pause.json"
node tools/vm-agent.mjs action reset --base-url "$URL" \
  --state "$QA/pause.json" --command-id native-reset-001 >"$QA/reset.json"
node tools/vm-agent.mjs action stop --base-url "$URL" \
  --state "$QA/reset.json" --command-id native-stop-001 >"$QA/stop.json"
node tools/vm-agent.mjs action close --base-url "$URL" \
  --state "$QA/stop.json" --command-id native-close-001 >"$QA/close.json"
node --input-type=module - "$QA" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
const read = name => JSON.parse(readFileSync(join(process.argv[2], name + '.json')));
assert.equal(read('before').session, null);
for (const name of ['created', 'step', 'run', 'pause', 'reset', 'stop', 'close'])
  assert.equal(read(name).ack, 'completed');
assert.equal(read('step').session.executed_count, '1');
assert.equal(read('trace').session.run_id, read('step').session.run_id);
assert.equal(read('run').session.state, 'running');
assert(['paused', 'halted', 'expired'].includes(read('pause').session.state));
assert.equal(read('reset').session.session_id, read('created').session.session_id);
assert.notEqual(read('reset').session.run_id, read('created').session.run_id);
assert(BigInt(read('reset').session.run_generation) > BigInt(read('created').session.run_generation));
assert.equal(read('reset').session.executed_count, '0');
assert.equal(read('reset').session.state, 'paused');
assert.equal(read('stop').session.state, 'stopped');
assert.equal(read('stop').session.disposal_failed, false);
assert.equal(read('close').session, null);
console.log('PASS real owned-helper VM agent control acceptance');
JS
printf 'Local acceptance reports: %s\n' "$QA"
```

Run this as a stop-on-error shell script (`set -eu`); after any nonzero CLI
status, stop the sequence and retain stderr plus reports instead of replaying.
The normal smoke expects setup to finish before expiry. If it expires, preserve
that evidence and investigate the toolchain/environment; do not rewrite the
fixture or extend the lifetime to manufacture success.

Reset's transient starting/pending state is published by the backend while its
POST awaits the initial handshake; the final successful POST reply is completed
with a new run/generation. A separately issued explicit GET may observe that
transient state, but this timing-sensitive observation is not a requirement of
the smoke. The authored suite deterministically checks pending and expired
responses. `owned_vm_debugger/owner.rs` methods `Owner::start`, `Owner::handle` and
`Owner::complete` establish
the corresponding real state transitions; `answer` copies the completed Run
view synchronously before the actor can process another tick.

## Opcode evidence ledger

```sh
node tools/vm-agent.mjs create-opcode-ledger --definition reviewed-vm.json
node tools/vm-semantics.mjs create-ledger reviewed-vm.json new-ledger.json
```

Both routes reuse the UI's existing `createLedger` model and return a directly
reimportable `reb-vm-opcode-ledger-v1` document with empty entries. Its hash binds
the exact definition file bytes, including whitespace. Creation assigns no
meanings, citations or test results. `create-opcode-ledger` writes JSON only to
stdout; `create-ledger` uses the explicit private no-clobber file route above.

`node tools/vm-agent.mjs opcode-ledger --definition reviewed-vm.json --input reviewed-ledger.json`
imports the strict [opcode evidence ledger](../../protocol/vm-opcode-ledger-v1.md),
returns the unchanged validated ledger for explicit export, and reports observed,
inferred, unmodeled and missing-entry counts over the declared opcode table.
It binds the exact definition file hash, not runtime or bytecode identity.
Handler locations, source artifact/event citations, test reports and unresolved
questions remain supplied unverified evidence. It does not promote unknown
semantics, execute tests, resolve citations or contact a network endpoint.
