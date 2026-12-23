# Documentation

## Architecture decisions

- [Origin Trace backend boundary](architecture/origin-trace-backend-boundary.md)
  defines the Rust migration target while keeping the Brave evidence backend
  and native protocols stable.

This index separates the implemented architecture and operating guides from the
broader product direction. Source and versioned protocol files are the
final authority for current behavior.

## Start here

- [Project overview and quick start](../README.md)
- [Safety, authorization, and capture policy](../SAFETY.md)
- [Technical architecture](./architecture/technical-architecture.md)
- [System architecture](./architecture/system-architecture.md)
- [Feature roadmap](./product/feature-list.md)
- [Feature catalog](./product/feature-catalog.md)
- [Contributor guide](../CONTRIBUTING.md)
- [Windows/Linux build guide and support status](development/windows-linux-build.md)

Coding agents should also read the repository contract in
[AGENTS.md](../AGENTS.md). It routes UI, Brave, and handoff work to the focused
skills under `.agents/skills/`.

## Development workflows

- [Local Codex and Claude Code workflows](development/local-coding-agents.md):
  explicit session selection, same-machine MCP client configuration, guarded
  CLI inspection, exact evidence correlation, and offline client authoring
  with synthetic tests
- [Agent cookbook](development/agent-cookbook.md): exact MCP tool calls for
  checking a capture, finding Wasm modules and samples, waiting for activity,
  and following native requests
- [Agent feature coverage](development/agent-feature-coverage.md): every
  Origin Trace feature, the operations behind it and the permission level it
  needs, with what is not exposed and why.
- [Agent swarm playbook](development/agent-swarm-playbook.md): how several
  agents split, test and merge the work on one captured virtual machine.
- [vmre](../tools/vmre_kit/README.md): a few commands from a captured page to
  the handlers and the program of its interpreter, in JavaScript or Wasm.
- [Twin runs](../tools/twin_runs/README.md): comparing two stored sessions of
  one page to see whether capture changed what it did, and what each capture
  costs a page that times itself
- [Document-start Console scripts](development/console-document-start-scripts.md):
  enabling the separately armed experiment, writing a rule that cannot widen,
  and the example snippet for the local synthetic page
- [Fast local Brave builds](development/fast-browser-builds.md)
- [Origin Trace + Brave paired release](development/paired-release.md):
  the v0.6.1 build runbook, browser build, provenance, pinned hosting,
  pairing pin and publication
- [Brave distribution builds](development/brave-distribution.md)
- [Filter lists for one session](development/brave-filter-lists.md): Shields'
  lists in a `make live` session, what they change, and how a session records them
- [Parity with the official Brave](development/brave-parity.md): what a page
  can tell apart, how to measure it again, and how to keep
  the pin current
- [v0.3.2 companion-only release](development/companion-release.md) (historical)
- [October 21, 2026 integrated development build](development/dev-build-2026-10-21.md):
  source revisions, available companion preview, validation results, and remaining
  portable-browser packaging work

- [Opt-in passive public-demo QA](development/public-demo-passive-qa.md):
  bounded observations with explicit capture and integration limits

## Architecture and contracts

- [Native proxy container architecture](./architecture/native-proxy-containers.md)
  documents the exact pinned Brave container path and preparation-only stage.

- [Technical architecture](./architecture/technical-architecture.md)
- [System architecture](./architecture/system-architecture.md)
- [System architecture diagram](./architecture/system-architecture.svg)
- [Artifact transfer channel](./architecture/artifact-transfer-channel.md)
- [Shared protocol](../protocol/README.md)
- [Origin Trace behavior and limits](./product/origin-trace-reference.md)

## Product direction

- [Feature roadmap](./product/feature-list.md)
- [Feature catalog](./product/feature-catalog.md)
- [WireBrowser parity inventory](./product/wirebrowser-parity.md)

The roadmap describes the intended product surface. Versioned feature documents
below capture bounded designs and implementation contracts. A design document
can include follow-up work, so confirm present behavior in source and the
current product path. A **Retired** document is kept as a record of a feature
that Origin Trace no longer has.

## Versioned feature designs

- [WASM captured module inspection v1](./product/wasm-inspection-v1.md)
- [WASM offline function runs v1](./product/wasm-offline-runner-v1.md)
- [Reading values from a replay v1](./product/value-replay-v1.md)
- [The replay tool v1](./product/replay-tool-v1.md)

- Retired: [Action Scope Policy v1](./product/action-scope-policy-v1.md)
- [Analysis catalog v1](./product/analysis-catalog-v1.md)
- [Anti-bot VM detection v1](./product/anti-bot-vm-detection-v1.md)
- [VM Dynamic Debug v1](./product/vm-dynamic-debug-v1.md)
- [Native JavaScript dispatch-site probe v1](./product/native-js-dispatch-v1.md)
- [Native JavaScript invocation identity v1](./product/native-js-invocation-v1.md)
- [Native debugger v1](./product/native-debugger-v1.md)
- [API Collection v1](./product/api-collection-v1.md)
- Retired: [Automation Recipes v1](./product/automation-recipes-v1.md)
- [Decoder Tools v1](./product/decoder-tools-v1.md)
- Retired: [Heap Reference Inspection v2](./product/heap-reference-inspection-v2.md)
- Retired: [HTML Response Preview v1](./product/html-response-preview-v1.md)
- Retired: [Traffic Content Search v1](./product/traffic-content-search-v1.md)
- Retired: [Live Object Experiment v1](./product/live-object-experiment-v1.md)
- [Local Analyst Workspace v1](./product/local-analyst-workspace-v1.md)
- [Evidence names v1](./product/evidence-names-v1.md)
- Retired: [Memory Origin Trace v1](./product/memory-origin-trace-v1.md)
- Retired: [Repeater v1](./product/repeater-v1.md)
- Retired: [Request Interception v1](./product/request-interception-v1.md)
- [Request Origin Trace v1](./product/request-origin-trace-v1.md)
- Draft: [Flow graph v3: request lineage and VM evidence](./product/flow-graph-v3.md),
  extending the implemented [flow graph v2](../protocol/flow-graph-v2.md)
  contract
- Retired: [Request Field Hypothesis Test v1](./product/request-field-hypothesis-test-v1.md)
- Retired: [Request Field Provenance v1](./product/request-field-provenance-v1.md)
- Retired: [Request Value Test v2](./product/request-value-test-v2.md)
- [Request Signal Profile v1](./product/request-signal-profile-v1.md)
- Retired: [Runtime Hooks v1](./product/runtime-hooks-v1.md)
- [Web Audio function-call capture v1](./product/web-audio-call-capture-v1.md)

## Subsystem guides

- [Origin Trace UI and macOS application](../apps/research-ui/README.md)
- [Event broker](../services/event-broker/README.md)
- [Artifact receiver](../services/artifact-receiver/README.md)
- [Recorder](../services/recorder/README.md)
- [Brave workspace](../browser/README.md)
- [Brave integration overlay](../browser/integration/brave/README.md)
- [Development tools](../tools/README.md)

Keep product planning and architecture here. Keep setup, operation, and
troubleshooting beside the subsystem they describe so implementation and usage
stay synchronized.
