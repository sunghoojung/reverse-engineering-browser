# WireBrowser Parity Inventory

This inventory pins the external comparison to WireBrowser commit
`77e1e48ceb4acaef0356877ee2d09391763613cc` from 2026-04-17. The source of
truth is the upstream repository at
<https://github.com/fcavallarin/wirebrowser>. A feature is complete here only
when the equivalent researcher workflow works through REB's local-first,
bounded evidence architecture. Matching a panel name is not sufficient.

The tools that drove the page through the Chrome DevTools Protocol (CDP) were
removed on purpose in `2a52287`. Their rows say **Removed** and are not gaps to
close.

## Browser and source workflow

| WireBrowser capability | REB status | Evidence or remaining work |
| --- | --- | --- |
| Managed browser and page selection | Implemented | The app and `make live` launch an isolated Brave profile. The native Console and the debugger act on one document the researcher selects and authorizes. |
| Global or page-specific action scope | Removed | [Action Scope Policy v1](./action-scope-policy-v1.md) chose which disposable pages Request Interception and Automation Recipes could change. It was removed with them. |
| Parsed-script catalog and source viewer | Implemented | Sources provides page, frame, and captured-artifact trees, quick open, search, line navigation, source maps, and bounded source loading. |
| Debug console and breakpoint controls | Implemented | The native [Console](../../protocol/native-console-v4.md) runs explicit commands. The [native debugger](./native-debugger-v1.md) records what watch rules match without pausing; a session that turns on the pausing experiment also has pause, resume, stepping, line and conditional breakpoints, logpoints, the call stack and scopes. |

## Memory and runtime control

| WireBrowser capability | REB status | Evidence or remaining work |
| --- | --- | --- |
| Live object search | Removed | An explicit Console command can read an object of the selected document. |
| Heap snapshot search | Removed | [Heap Reference Inspection v2](./heap-reference-inspection-v2.md) was removed with the Memory screen. Origin Trace takes no heap snapshot. |
| Heap comparison | Removed | It compared two snapshots of the Memory screen and was removed with it. |
| Breakpoint-driven origin trace | Removed | [Memory Origin Trace v1](./memory-origin-trace-v1.md) sampled the heap at debugger pauses and was removed. |
| Expose or patch a live object | Removed | [Live Object Experiment v1](./live-object-experiment-v1.md) was removed. An explicit Console command can change an object of the selected document. |
| Runtime hooks and return overrides | Removed | [Runtime Hooks v1](./runtime-hooks-v1.md) was removed. [Armed functions](./native-js-invocation-v1.md) record the calls of a chosen function; nothing overrides a return value. |

## Network workflow

| WireBrowser capability | REB status | Evidence or remaining work |
| --- | --- | --- |
| Request inspection and filtering | Implemented | Traffic provides normalized request lifecycle, headers, payload metadata, timing, initiator, response, and signal inspection. |
| Request interception | Removed | [Request Interception v1](./request-interception-v1.md) was removed. No tool edits, blocks or replaces a request. |
| Repeater | Removed | [Repeater v1](./repeater-v1.md) had editable credential-free requests, immediate cancellation, bounded session history, scoped variables, resolved-request copying, and response comparison inside the disposable request-lab BrowserContext. |
| API Collection | Templates only | [API Collection v1](./api-collection-v1.md) adds atomic local persistence, a folder tree of any size, root/folder/request variables, editable saved requests, and **Save to Collection** on a Traffic request. Running a saved request and its history were removed with Repeater. |

## Automation and tools

| WireBrowser capability | REB status | Evidence or remaining work |
| --- | --- | --- |
| Browser-context scripts | Partly | [Automation Recipes v1](./automation-recipes-v1.md) was removed. The Console runs a script on demand, and its separately armed [document-start scripts](../development/console-document-start-scripts.md) run one before a new page's own code. There is no created or after-load trigger and no recipe library. |
| Local Node-style analyst scripts | Implemented | [Local Analyst Workspace v1](./local-analyst-workspace-v1.md) adds reusable async scripts over a frozen evidence snapshot, private variables, text-only logs and results, isolated helper processes, and cancellation. A run has no deadline. |
| Decoder chains | Implemented | [Decoder Tools v1](./decoder-tools-v1.md) adds explicit, branchable byte transformations for Base64, Base64URL, hex, URL components, HTML entities, Base36, gzip, zlib, raw deflate, and JSON, with binary-safe views, no size limit, and cancellation. |
| JWT inspection | Implemented | Decoder Tools v1 adds compact-token inspection, separately initiated HS256, HS384, and HS512 verification, explicit unsigned-token creation, claim-time warnings, and clear trust labels. |
| MCP tools for an agent | Implemented | `reb-api mcp` serves the backend's [HTTP API](../../protocol/http-api.md) as local stdio tools at one of four permission levels ([local coding agents](../development/local-coding-agents.md)). The app has an [agent dock](../../apps/research-ui/README.md#in-app-agent) with the same levels. |
| Scratchpad and reusable files | Implemented | Local Analyst Workspace adds a permission-restricted, atomically replaced folder and file library with stable IDs, generation conflicts, four scratchpad languages, and non-executable notes. |

## Status

Every WireBrowser workflow in this inventory either has an implemented REB path,
with REB-specific isolation, bounds, evidence ownership, and privacy rules, or
was removed on purpose. Future comparisons must pin a new upstream revision
before adding gaps to this inventory.
