# Agent feature coverage

Every user-facing Origin Trace feature, mapped to the `reb-api` operations an
agent calls for it. Tool names are OpenAPI operation IDs, so the same names
work in the in-app agent, in `reb-api mcp`, and with `reb-api call`.
[`protocol/openapi.json`](../../protocol/openapi.json) owns the contract and
[`x-reb-mcp`](../../protocol/http-api.md#permission-levels-and-content-reads) owns which tools a
connection lists.

**Level** is the lowest permission level at which the in-app agent, or a
client started with `reb-api mcp --permission`, can use the feature:

- **R**: Read only. Structural reads, with captured content withheld.
- **A**: Ask for actions, and Auto-approve actions. The same tools; Ask needs
  Allow once per action, Auto-approve does not.
- **F**: Full access. Content reads, local store paths and drafts, and the
  agent's own live capture sessions.

**Status** says whether an agent could use the feature before this change
(*Covered*), can now (*Added*), can use part of it (*Partial*, with what is
missing), or cannot, with the reason (*Not exposed*). Operations marked "Ask"
in the cookbook are the same as level A here.

Recipes for the calls are in the [agent cookbook](agent-cookbook.md).

## Session and capture

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Session identity, capture mode, capture options, admission | `get_session_context` | R | Covered; now also reports `mcp_admission` (the level) |
| What a capture recorded, gaps, checks | `get_session_summary` | R | Covered |
| Whether the stored session holds everything its capture produced, and what is missing, lost or left out | `get_session_completeness` (the verdict is also in `get_session_summary`) | R | Covered |
| Backend health and local store paths | `get_health` | F | Covered; in the dock only at Full access, because it names local paths |
| Capture state in the sidebar | `get_session_context`, `get_session_summary` | R | Covered |
| Stop probes, Clear events (Fingerprinting buttons) | `capture_action` `stop`, `clear` | A | Covered |
| Whether capture changed what a page did | `start_live_session` for each run, then `tools/twin-runs.py` over their `session_dir`s | F | Partial ([recipe 35](agent-cookbook.md#35-check-that-capture-did-not-change-what-the-page-did)): the comparison is a shell tool, because an operation reads the one session its backend serves |
| Wait for new activity after an action | `wait_for_events` | R | Covered |
| Start a live capture session with named options | `start_live_session` (MCP) or `reb-api session start` | F | Covered for outside clients; Added for the in-app agent |
| Open a URL, click, type, press, scroll, list inputs in that session | `session_action` | F | Covered for outside clients; Added for the in-app agent |
| Read the session's tabs and popup windows, and the active page as a snapshot with element refs | `get_browser_tabs`, `get_browser_snapshot` (page text with Full access) | F | Added; acts only on a session the agent started, needs Accessibility |
| Screenshot of the active page, with refs drawn | `get_browser_screenshot` | F | Added; a content read, needs Screen Recording; the in-app LangGraph loop passes text only, so its model is told the image was not shown |
| Click, hover or type by ref, navigate, new tab, back, forward, reload, switch or close a tab, wait for the page to settle | `browser_action` | F | Added; each result's `events_after` reads the records stored since that action started |
| Reset both Wasm sample budgets without a new session | `session_action` `reset_wasm_sample_budgets` | F | Covered for outside clients; Added for the in-app agent |
| End a session the agent started | `session_action` `end` | F | Covered; the connection now returns to the session it was opened on |
| New Live Session… for the researcher's own capture | none | none | Not exposed: SAFETY.md keeps the researcher's session under the researcher's control; the agent starts its own sessions instead |
| macOS Keychain for the researcher's session | none | none | Not exposed: New Live Session… has no Keychain choice (app sessions use the isolated profile; `REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN` covers only the automatic launch), and agent sessions never use the macOS Keychain (SAFETY.md) |
| Open Live Workspace, Quit, window menus | none | none | Not exposed: window management of the app itself |

## Live session options and capture switches

Every option is off unless the start names it, and none is inherited.

| Option | `start_live_session` field | Level | Status |
| --- | --- | --- | --- |
| Page to open | `url` | F | Covered |
| Wasm `br_table` dispatch | `wasm_dispatch` | F | Covered |
| Wasm `call_indirect` targets | `wasm_call_indirect` | F | Covered |
| Sampling budgets per function and per indirect site | `wasm_samples_per_function`, `wasm_samples_per_indirect_site` | F | Covered |
| Every Wasm record, with no window or browser ceiling | `wasm_every_record` | F | Covered |
| Function allow and deny lists, module allowlist | `wasm_function_allow`, `wasm_function_deny`, `wasm_module_allowlist` | F | Covered |
| Guest adapter recipe | `guest_adapter` | F | Covered |
| JavaScript dispatch sites | `js_dispatch_sites` | F | Covered |
| Ignore page `debugger;` statements | `quiet` | F | Covered |
| Pausing debugger experiment | `native_debugger` | F | Covered |
| Complete recording experiment (request content, request stacks and every step, with the page allowed to wait for room) | `complete_recording` | F | Covered ([recipe 34](agent-cookbook.md#34-record-a-page-completely-experiment)); off unless named, refused beside a contradicting option or on a Brave without `--reb-complete-recording` |
| Light recording experiment (the page's outside inputs, no steps, compilers on) | `light_recording` | F | Covered ([recipe 34](agent-cookbook.md#34-record-a-page-completely-experiment)); off unless named, refused beside `complete_recording`, Wasm sampling or a Brave whose V8 lacks `--reb-recording-inputs` |
| Capture category mask, an optional time limit, loopback-only fixtures | `category_mask`, `duration_seconds`, `localhost_only` | F | Covered; unset, a session runs until it is ended |
| Request call stacks | `request_stacks` | F | Covered |
| Document-start Console permission | `document_start` | F | Covered |
| Invocation sites from a file, or the agent's saved set | `js_invocation_sites`, `js_invocation_saved_sites` | F | Covered |
| Request content (paths, queries, bodies, headers, cookies, every response body whole with media and fonts) | `request_content` | F + sensitive | Covered; on by default, as in the app, and `false` turns it off |
| Canvas images | `canvas_images` | F + sensitive | Covered; on by default, as in the app |
| Invocation value digests | `js_invocation_digests` | F + sensitive | Covered; on by default with named sites and request content |
| Publish the canonical endpoint, Brave binary, start timeout | `publish_canonical_endpoint`, `brave_binary`, `timeout_seconds` | F | Covered |
| Browser-internal pages and extension traffic | `browser_internal`, `extension_traffic` | F | Added; off by default, as in the app |
| A new, empty browser profile for one session | `fresh_profile` | F | Added; sessions otherwise share the agent research profile |
| Packaged-app opt-outs (`REB_NATIVE_WASM_DISPATCH=0` and similar) | `false` for the matching switch | F | Covered: agent sessions take the app's defaults and name `false` to opt out |

## Traffic

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Request table with exact totals, sort, order and filter tokens (`domain:`, `status-code:` and the rest) | `get_requests` (`q`, `sort`, `order`, `type`, `tab_id`, `domain`, `failed`, `third_party`, `through`) | R | Covered |
| Browser tabs and request owners | `get_requests` `tab_id`; `get_events` | R | Covered |
| Timing strip (request starts over time) and its range filter | `get_requests` (`since`, start times in rows) | R | Covered; the chart itself is drawn by the page |
| General tab | `get_requests`, `get_events` per member | R | Covered |
| Headers tab | `get_request_headers` | R | Covered; header values are returned at Full access and withheld below it, and the text reads return header blocks only at Full |
| Payload tab (request body) | `get_artifact_text` on the `request_body` artifact | F | Added (before: binary only, refused by MCP) |
| Preview and Response tabs (response body) | `get_artifact_text` on the `response_body` artifact; `get_source_format` for JSON and JavaScript bodies | F | Added; Preview's rendered image or page is drawn by the page and stays there |
| Cookies tab and cookie provenance | `get_request_cookies`, `get_cookie_provenance` | R | Covered; cookie values and received lines are returned at Full access and withheld below it, and the text reads return cookie lists only at Full |
| Initiator tab (call stack) | `get_request_stack` | R | Covered |
| Timing tab | `get_events` for the request's records | R | Covered |
| Signals tab | `get_request_signal_profile` | R | Covered |
| Backend (Stack, Hosts & routes) | `get_backend_map` with the Traffic filters or `rows` | R | Added; derived names, counts, templates and short tokens only, so it is listed at every level |
| Export… → HAR (selected request or filtered list), Copy as cURL and Copy as fetch | `export_requests_har` (`rows`, or the list's filters and `through`) | F | Added; Full access only, because the archive holds headers, credential values and bodies. A long list is read in pages, each a complete archive of its rows |
| Recording streams (complete recording): verdicts, per-function counts, executed steps, every run of a site, which place dispatches an interpreter and the order of its handlers, where an event stands | `list_recording_streams`, `get_recording_functions`, `get_recording_steps`, `get_recording_site_executions`, `get_recording_dispatchers`, `locate_recording_event` | R | Added; all but the last also read a replay of the recording with `replay`; names functions by module hash and offsets or by source range and never returns source, bytecode or values, so it is listed at every level |
| Guest VMs of a recording: which value is the position, the program, the registers, the stack; what each instruction did; everything held at a step; where a value came from | `get_vm_states`, `get_vm_machine`, `get_vm_program`, `get_vm_steps`, `get_vm_state`, `get_vm_value`, `trace_vm_value`, `get_vm_pictures` | F | Added; Full access only, because every value is captured content |
| Guest VMs of a recording: find them | `vm_state_action` | F | Added; runs the recorded code again, offline, only with `confirm_offline_execution` |
| Recording streams: the source text of one recorded JavaScript function, or of every handler of a dispatcher | `get_recording_function_source` (`replay` too) | F | Added; Full access only, because it returns captured source |
| WebSocket rows and one connection: state, close code, who closed it, messages and bytes per direction, loss | `get_requests` with `type` `socket`, `get_websocket` | R | Added; the close reason, the sub-protocol and a failure's message are returned at Full access and withheld below it |
| Messages tab: the list, its filters by direction, opcode, size and time | `get_websocket_messages` | R | Added; previews are returned at Full access and withheld below it |
| Messages tab: text filter, one message whole | `get_websocket_messages` `q`, `get_websocket_message` | F | Added; Full access only, because both read what the messages say |
| Recording streams: the values a replay read at the places its recipe names, each with its step | `get_recording_values` | F | Added; Full access only, because it returns what the page held |
| Evidence tab and Inspect observations & artifacts | `get_events`, `get_artifacts` with filters | R | Covered |
| Trace origin | `get_origin_trace` | R | Covered |
| Decode value | `decoder_action` `transform` with the value | A, or F to read the value | Partial: below Full access captured values are omitted, so the agent can decode only values it can see or the researcher pinned |
| Related VM candidates | `get_vm_analysis` | A | Covered |
| Save to Collection | `get_api_collection`, `replace_api_collection` | F to read, A to write | Covered; the dock reads the Collection only at Full access, because it holds the researcher's drafts |
| Rename request (evidence names) | `get_analyst_workspace`, `analyst_action` `replace_local_analyst_workspace` | F to read, A to write | Covered; names live in one Analyst file |
| Copy URL | none | none | Not exposed: clipboard only; the URL is in `get_requests` |
| Column choice, widths, pane layout | none | none | Not exposed: per-viewer layout stored in the page |

## Sources

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Source tree, Captured tab, Open file, quick open | `get_artifacts` (`kind`, `host`, `frame_id`, `sha256`) | R | Covered |
| Source text in the editor | `get_artifact_text` (pages of 64 KiB); `get_source_format` (`start_line`, `line_count`) | F | Added |
| Pretty print `{ }` | `get_source_format` | A (layout), F (text) | Covered; below Full access the laid-out text is omitted, at Full access request and response bodies are laid out too |
| Search text in all retained files | `search_artifact_text` (literal or `regex`) | F | Added; the page uses the same route, so Sources and agents search every file whole with exact counts |
| Find in source, Go to line | `search_artifact_text` (`artifact_id`), `get_artifact_text` (`offset`) | F | Added |
| Inspect (Wasm disassembly) | `inspect_wasm` with `row_offset` or `byte_offset`, `row_limit`, `sections` | R (structure), F (instruction text) | Added row windows over every row of any module; below Full access row text is omitted |
| Find in Inspect | `search_wasm_inspection` (`q`, `match_offset`, `match_limit`) | F | Added; counts and pages every match in every row |
| Graph (basic-block graph) | `get_wasm_functions`, `get_wasm_function_graph` | R | Covered |
| Wasm function names (Inspect, Graph, Flow) | Read: `analyst_name` and `analyst_names` in `inspect_wasm`, `get_wasm_functions`, `get_wasm_function_graph`, `get_wasm_pseudocode`, `get_xrefs`, `get_flow_graph`, `get_request_stack`. Write: `analyst_action` `set_wasm_function_name`, or many at once with `wasm_annotation_action` `set_wasm_annotations` | R to read, A to write | Added; names are joined at every level, and writers of different functions never conflict |
| Wasm comments (shown and written in Readable) and the list of what is named, unnamed or commented | `get_wasm_annotations`; `analyst_comment` in `inspect_wasm`, `analyst_comments` in `get_wasm_function_graph` and `get_wasm_pseudocode`. Write: `wasm_annotation_action` `set_wasm_annotations` | R to read, A to write | Added |
| Carry annotations… (names and comments carried to another build of a module) | `wasm_annotation_action` `carry_wasm_annotations` with `dry_run` | A | Added |
| Run offline… (one function in the stubbed local interpreter) | `run_wasm_function` | F | Added; Full access only, because a run's outcome, fuel, import calls, timing and expectations all disclose computed values |
| Stored offline runs | `get_wasm_runs` | F | Added; Full access only, for the same reason |
| Memory a stored run read | `get_wasm_run_memory` with `start`, `length` | F | Added; reads of any size in pages, Full access only for the same reason |
| Inspect identification summary, Details and Functions menu badges | `get_wasm_identification` with `row_offset`, `row_limit` | R (structure), F (matched bytes `hex`) | Added |
| Readable (lifted function) | `get_wasm_pseudocode` with `line_offset`, `line_limit` | R (structure, ranges, callees), F (lifted text) | Added; below Full access the lifted text is omitted |
| Compare with (Wasm module diff) | `get_wasm_module_diff` with `status`, `row_offset`, `row_limit` | R | Added; structure only, so nothing is omitted below Full access |
| Trace value (complete Wasm value flow for one operand or local, through calls) | `get_wasm_value_flow` with `node_offset`, `node_limit`, `source_*`, `sink_*`, `join_*`, `control`, `interprocedural` | R (structure), F (instruction text) | Added; paged, no node or depth cap; below Full access `text` and `expression` are omitted |
| Callers in Trace value (direct call sites of a Wasm function) | `get_wasm_call_sites` with `offset`, `limit` | R | Added; structure only |
| Map (entropy and kind map) | `get_artifact_map` | R | Covered |
| Facts | `get_source_facts`, `list_source_fact_rows` | A | Covered |
| Track calls (saved invocation sites) | `get_js_invocation_sites`, `resolve_js_invocation_site`, `js_invocation_site_action` | R to read, A to change | Covered |
| Static cleanup (deobfuscation) | `get_deobfuscation` | A (structure), F (transformed source) | Covered |
| Decode range | `decoder_action` with bytes read by `get_artifact_text` `encoding=hex` | F | Partial: two calls instead of one selection |
| Rename | `analyst_action` (evidence names file) | A | Covered |
| Cross-references for the selection (X) | `get_xrefs` | R | Covered |

## VM

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Findings and handlers | `get_vm_analysis`, `get_vm_opcode_workspace` | A | Covered (they write a derived cache, so they are actions) |
| Execution and host links | `get_vm_host_links` | A | Covered |
| Live fixture (owned VM debugger) | `get_vm_debugger`, `get_vm_debugger_trace`, `vm_debugger_action` | R to read, A to run | Covered |
| Opcode experiments | `get_owned_opcode_experiments`, `run_owned_opcode_experiment` | R to read, A to run | Covered |
| Analysis packs | `vm_pack_apply`, `vm_pack_compare` | R | Covered |
| Guest bytecode snapshots | `get_artifacts` `kind=bytecode_buffer`, `get_artifact_text` `encoding=hex` | F | Added |
| Static bytecode, Contextual, Opcode ledger | none; `vm_pack_apply` and raw bytes cover the inputs | none | Partial: these views decode researcher-imported definitions in the page and store nothing a server could read. The agent applies a declarative pack server side with `vm_pack_apply` and reads bytecode with `get_artifact_text` |

## Fingerprinting and Flow

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Overview, Activity, Request link | `get_events` (category and type filters), `get_request_signal_profile` | R | Covered |
| Stop probes, Clear events | `capture_action` | A | Covered |
| Flow Lineage: load a trace, steps, events | `get_origin_trace`, `get_events` | R | Covered |
| Flow Timeline: tracked calls and Wasm samples in record order | `get_events` (type and session filters, `after` paging) | R | Covered |
| Flow CFG: a Wasm function's basic blocks | `get_wasm_function_graph`, `get_wasm_functions` | R | Covered |
| Flow graph: every recorded stack across frames, realms, JavaScript, eval and Wasm | `get_flow_graph` (pages by `cursor` and `generation`) | R | Added |
| Flow graph: the stacks through a selected card or one request, lit on the graph | `get_flow_graph_paths` (`node`, `process_id` with `request_id`, or `digest`) | R | Added |
| Flow graph and Sources Graph layout: node corners and edge routes from Triskel for node sizes and edges the caller sends | `post_graph_layout` | A | Added; it reads no evidence, but it starts a contained layout worker, so it needs actions |

## Evidence screen and metadata packages

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Observations, Selected record, Previous, Next | `get_events`, `get_artifacts` with cursors | R | Covered |
| Metadata package export | `export_evidence_package` | R | Covered; the page's Save dialog is the page's |
| Validate a supplied package | `validate_evidence_package` | R | Covered |
| Compare supplied packages | `compare_evidence_packages` | R | Covered |

## Collection, Analyst and notebook

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Collection folders, requests, variables | `get_api_collection`, `replace_api_collection` | F to read, A to write | Covered |
| Analyst folders, scripts and notes | `get_analyst_workspace`, `analyst_action` `replace_local_analyst_workspace` | F to read, A to write | Covered |
| Run and cancel a saved script, run history | `get_analyst_runner`, `analyst_action` `run_local_analyst_script`, `cancel_local_analyst_script` | R to read, A to run | Covered |
| Investigation notebook | `get_analyst_workspace`, `analyst_action` (the notebook is an Analyst file) | F to read, A to write | Covered |

## Tools

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Decoder chain | `get_decoder_state`, `decoder_action` `transform` | R to read, A to run | Covered |
| JWT inspect, verify and create | `decoder_action` `jwt_inspect`, `jwt_verify`, `jwt_create` | A | Covered |
| Float32 comparison | `compare_float32` | R (words or bytes the caller sends), F (a stored artifact, whose words are its bytes) | Covered |
| Analysis catalog | `get_analysis_catalog` | R | Covered |

## Docks and panels

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Cross-references dock | `get_xrefs` | R | Covered |
| Console: documents, frames, connect, evaluate, messages | `get_native_console`, `native_console_action` | A | Covered |
| Console document-start scripts | `native_console_action` `arm_document_start`, `clear_document_start`; `get_native_console_document_start` | A | Covered |
| Console snippets, filter, command history | none | none | Not exposed: editor state of the panel; the agent evaluates any source directly |
| Live Wasm memory and calls | `get_live_wasm`, `live_wasm_action` | A | Covered; a current Brave has no peer, so it reports unsupported |
| Native debugger (breakpoints, stepping, scopes, watch) | `get_native_debugger`, `native_debugger_action` | A, F for paused values | Covered ([recipe 32](agent-cookbook.md#32-pause-a-page-and-read-its-values-experiment)) in a session started with `native_debugger`; any other session reports the pausing debugger unsupported and refuses every action |
| Debugger sidebar Observations: watch rules, waiting on a request, listener, timer, CSP violation, exception or DOM mutation | `native_console_action` `runtime` `watch` to arm; `wait_for_events` and `get_events` with `type` to wait and read (`debugger_observation`: site and `stack_read`); `get_request_stack` `observation_sequence` | A to arm, R to wait and read | Covered ([recipe 25](agent-cookbook.md#25-break-on-a-request-a-click-handler-or-a-csp-violation-without-pausing)); records come from fixtures until a Brave build serves them |
| Agent dock (provider, model, transcript, permission) | none | none | Not exposed: the agent's own controls stay with the researcher |

## Workspace chrome

| Feature | Operations | Level | Status |
| --- | --- | --- | --- |
| Command palette search | `get_requests` `q`, `get_artifacts`, `search_artifact_text` | R, F for text | Covered through the reads it searches |
| Investigation Back, Forward, Clear history | none | none | Not exposed: the viewer's navigation history |
| Appearance (theme), sidebar collapse, pane sizes | none | none | Not exposed: per-viewer visual preferences |

## Totals

The tables have 131 rows.

- **118 rows are covered**: 84 marked Covered and 34 marked Added. The in-app
  agent can use every one of them at the level its row names, including session
  control at Full access.
- **4 rows are partial**: Decode value and Decode range need the value read
  first (Full access, or a pin), the Static bytecode, Contextual and Opcode
  ledger views decode researcher-imported definitions in the page, and comparing
  two sessions for what capture changed needs a shell.
- **9 rows are not exposed**, each for the reason in its row: per-viewer
  layout and preferences (columns, panes, theme, navigation history, Console
  snippets and history), the clipboard, the app's own windows and menus, the
  researcher's own session and its Keychain route, and the agent's own controls.
