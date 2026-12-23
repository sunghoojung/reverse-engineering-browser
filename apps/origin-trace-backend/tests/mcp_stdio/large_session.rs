//! Every read of a session far larger than one answer, through MCP to its
//! last row. A read whose answer is a cut summary with no way on fails here,
//! and so does a new read operation this file does not ask for.
use crate::support::{Mcp, Server, at_level, operation, specification, tool_names, tool_text};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

/// `x-reb-mcp.max_inline_json_bytes`, which no answer may pass.
const LIMIT: usize = 131_072;
const REQUESTS: u64 = 800;
const COOKIE_WRITES: u64 = 600;
/// The one more is a write of another cookie, which names a deep call stack,
/// and the last six are of the WebSocket.
const EVENTS: usize = (2 * REQUESTS + COOKIE_WRITES + 1 + 6) as usize;
/// The connection, and the messages it received: many small, one long.
const SOCKET: u64 = (1 << 48) + 1;
const MESSAGES: usize = 3_000;
const LONG_MESSAGE: usize = 400_000;
/// Small scripts the interpreter script created.
const COPIES: usize = 600;
/// Artifacts the reads name: the script, two Wasm builds and a source map.
const SCRIPT: &str = "9001";
const BUILD: &str = "9002";
const NEXT_BUILD: &str = "9003";
const MAP: &str = "9004";
const ARTIFACTS: usize = COPIES + 6;
const FUNCTIONS: usize = 2_000;
/// Blocks in function 0, so that its graph alone outgrows one answer.
const BLOCKS: usize = 500;
const SOURCES: usize = 3_000;
const FRAMES: u32 = 700;

/// Two builds of one module: a function of many blocks and `FUNCTIONS` more
/// with long names, each of which `step` changes.
fn module(step: usize) -> Vec<u8> {
    let mut text = String::from("(module (func (export \"dispatch\") (param i32) (result i32)\n");
    for block in 0..BLOCKS {
        writeln!(
            text,
            "(block (br_if 0 (i32.eq (local.get 0) (i32.const {block}))) (local.set 0 (i32.add (local.get 0) (i32.const {step}))))"
        )
        .unwrap();
    }
    text.push_str("(call 1 (local.get 0)))\n");
    for function in 1..=FUNCTIONS {
        writeln!(
            text,
            "(func (export \"handler_of_the_synthetic_interpreter_number_{function:05}\") (param i32) (result i32) (i32.mul (local.get 0) (i32.const {})))",
            function * 2 + step
        )
        .unwrap();
    }
    text.push(')');
    wat::parse_str(text).unwrap()
}

/// A script with one interpreter loop of 200 cases and many plain functions.
fn script() -> String {
    let mut text = String::from(
        "function run(code){let pc=0,stack=[];while(pc<code.length){switch(code[pc++]){",
    );
    for case in 0..200 {
        write!(text, "case {case}:stack.push({case});break;").unwrap();
    }
    text.push_str("default:return stack}}}\n");
    for function in 0..2_000 {
        writeln!(
            text,
            "function plain{function}(value){{return value+{function}}}"
        )
        .unwrap();
    }
    text
}

fn event(sequence: u64, kind: &str, request: u64, payload: &[u8]) -> Value {
    json!({"protocol_version": 3, "session_id": "1", "sequence_number": sequence.to_string(),
        "monotonic_time_ns": (sequence * 1000).to_string(), "navigation_id": "0", "frame_id": "3",
        "artifact_id": "0",
        "parent_event_id": "0", "request_id": request.to_string(), "process_id": 7,
        "thread_id": 1, "tab_id": 1, "category": "network", "type": kind, "flags": 0,
        "status_code": if kind == "request_completed" { 200 } else { 0 }, "error_code": 0,
        "encoded_data_length": "0", "decoded_body_length": "0",
        "resource_type": if request == 0 { 0 } else { 13 },
        "initiator_process_id": 0, "initiator_request_id": 0, "payload_encoding": "hex",
        "payload": hex::encode(payload), "payload_size": payload.len(), "payload_truncated": false})
}

/// One call stack of `FRAMES` functions, each of a script of its own, so that
/// each is a node of the flow graph.
fn stack() -> Vec<u8> {
    let mut out = b"RBSK".to_vec();
    for field in [1u16, 32, 16, 0] {
        out.extend(field.to_le_bytes());
    }
    for field in [FRAMES, FRAMES, 0, 0, 0] {
        out.extend(field.to_le_bytes());
    }
    for script in 1..=FRAMES {
        for field in [1, script, 40, 10] {
            out.extend(field.to_le_bytes());
        }
    }
    out
}

/// One `document.cookie` write, as protocol/native-network-v3.md lays the
/// record out, and the call stack it names.
fn cookie_write(name: &[u8; 3], value: &str, stack: Option<&[u8]>) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    (out[0], out[2], out[4], out[8]) = (1, 128, 1, 1);
    out[12..16].copy_from_slice(&3u32.to_le_bytes());
    out[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    out[20..24].copy_from_slice(&((value.len() + 4) as u32).to_le_bytes());
    if let Some(stack) = stack {
        out[5] = 6;
        out[24..40].copy_from_slice(&stack[32..48]);
        out[40..72].copy_from_slice(&Sha256::digest(stack));
    }
    out[72..104].copy_from_slice(&Sha256::digest(value));
    out[104..107].copy_from_slice(name);
    out
}

/// The log of the WebSocket (protocol/native-websocket-v1.md) and what its
/// record says of it: `MESSAGES` short texts, then a long one.
fn socket_log() -> (Vec<u8>, [u8; 128], u64) {
    let mut log = b"REBWSLOG\x01\0\x20\0".to_vec();
    log.resize(32, 0);
    let mut bytes = 0;
    for number in 0..=MESSAGES {
        let text = if number < MESSAGES {
            format!("message {number}")
        } else {
            "0123456789".repeat(LONG_MESSAGE / 10)
        };
        log.extend([1, 2, 1, 0b111, 0, 0, 0, 0]);
        for field in [number as u64, 2_300_000, text.len() as u64] {
            log.extend(field.to_le_bytes());
        }
        log.extend(text.as_bytes());
        bytes += text.len() as u64;
    }
    let count = MESSAGES as u32 + 1;
    let mut segment = [0u8; 128];
    segment[..6].copy_from_slice(&[1, 0, 128, 0, 1, 1]);
    segment[12..16].copy_from_slice(&count.to_le_bytes());
    segment[48..52].copy_from_slice(&count.to_le_bytes());
    segment[52..56].copy_from_slice(&count.to_le_bytes());
    segment[56..64].copy_from_slice(&bytes.to_le_bytes());
    segment[64..72].copy_from_slice(&(log.len() as u64).to_le_bytes());
    segment[72..80].copy_from_slice(&2_300_000u64.to_le_bytes());
    segment[96..].copy_from_slice(&Sha256::digest(&log));
    (log, segment, bytes)
}

/// The six records of the WebSocket, from `sequence` on. `log` names its artifact.
fn socket_events(mut sequence: u64, log: &str, segment: &[u8], bytes: u64) -> Vec<Value> {
    let mut recorder = [0u8; 80];
    recorder[..6].copy_from_slice(&[1, 0, 80, 0, 1, 0b111]);
    let mut opened = [0u8; 128];
    opened[..8].copy_from_slice(&[1, 0, 128, 0, 0, 0, 101, 0]);
    let mut closed = [0u8; 128];
    closed[..8].copy_from_slice(&[1, 0, 128, 0, 2, 0b111, 232, 3]);
    (closed[12], closed[16]) = (101, 1);
    closed[56..64].copy_from_slice(&(MESSAGES as u64 + 1).to_le_bytes());
    closed[64..72].copy_from_slice(&bytes.to_le_bytes());
    let start = (sequence + 1).to_string();
    [
        ("websocket_recorder", 0, &recorder[..]),
        ("request_started", SOCKET, b"GET feed.example.test"),
        ("websocket_opened", SOCKET, &opened),
        ("websocket_messages", SOCKET, segment),
        ("websocket_closed", SOCKET, &closed),
        ("request_completed", SOCKET, b""),
    ]
    .map(|(kind, request, payload)| {
        let mut record = event(sequence, kind, request, payload);
        record["resource_type"] = json!(0);
        match kind {
            "websocket_recorder" => {}
            "request_started" => {
                record["resource_type"] = json!(6);
                (record["loader_kind"], record["scheme_class"]) = (json!(12), json!(4));
            }
            _ => record["parent_event_id"] = json!(start),
        }
        if kind == "websocket_messages" {
            record["artifact_id"] = json!(log);
        }
        if kind == "request_completed" {
            record["status_code"] = json!(101);
        }
        sequence += 1;
        record
    })
    .to_vec()
}

fn store(server: &Server) {
    let root = server._root.path();
    let artifacts = root.join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let blob = |id: &str, kind: &str, mime: &str, url: &str, bytes: &[u8]| {
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), bytes).unwrap();
        json!({"protocol_version": 1, "artifact_id": id, "session_id": "1", "navigation_id": "2",
            "frame_id": "3", "parent_artifact_id": if url.contains("/chunk/") { SCRIPT } else { "0" }, "creator_event_id": "0", "kind": kind,
            "url": url, "mime_type": mime, "byte_size": bytes.len(), "sha256": hash,
            "sensitive": false, "content_path": format!("blobs/{hash}.bin")})
    };
    let address = "x".repeat(200);
    let mut manifest: Vec<Value> = (1..=COPIES)
        .map(|id| {
            blob(
                &id.to_string(),
                "javascript",
                "text/javascript",
                &format!("https://cdn.example.test/chunk/{id}/{address}.js"),
                format!("var chunk={};", id % 40).as_bytes(),
            )
        })
        .collect();
    manifest.push(blob(
        SCRIPT,
        "javascript",
        "text/javascript",
        "https://cdn.example.test/interpreter.js",
        script().as_bytes(),
    ));
    for (id, step) in [(BUILD, 0), (NEXT_BUILD, 1)] {
        manifest.push(blob(
            id,
            "wasm",
            "application/wasm",
            &format!("https://cdn.example.test/{step}.wasm"),
            &module(step),
        ));
    }
    let stack = stack();
    let mut record = blob(
        "9005",
        "stack",
        "application/x-reb-stack",
        "reb-stack:gid",
        &stack,
    );
    record["capture_origin"] = json!("request_stack");
    record["execution_context_id"] = json!("99");
    record["creator_event_id"] = json!("1");
    manifest.push(record);
    let sources: Vec<String> = (0..SOURCES)
        .map(|source| format!("webpack://synthetic/src/components/feature/{source:05}.ts"))
        .collect();
    let map = json!({"version": 3, "sources": sources, "names": [], "mappings": "AAAA"});
    manifest.push(blob(
        MAP,
        "source_map",
        "application/json",
        "https://cdn.example.test/interpreter.js.map",
        map.to_string().as_bytes(),
    ));
    let lines = |records: &[Value]| {
        records
            .iter()
            .map(|record| format!("{record}\n"))
            .collect::<String>()
    };
    let (log, segment, bytes) = socket_log();
    let first = EVENTS as u64 - 5;
    let mut record = blob(
        "9006",
        "websocket_messages",
        "application/x-reb-websocket-log",
        "wss://feed.example.test/ticks",
        &log,
    );
    record["capture_origin"] = json!("websocket");
    record["execution_context_id"] = json!("0");
    record["sensitive"] = json!(true);
    record["creator_event_id"] = json!((first + 1).to_string());
    manifest.push(record);
    std::fs::write(artifacts.join("manifest.jsonl"), lines(&manifest)).unwrap();
    let mut events = Vec::with_capacity(EVENTS);
    for request in 1..=REQUESTS {
        let target = format!("GET api{request}.example.test");
        for kind in ["request_started", "request_completed"] {
            let sequence = events.len() as u64 + 1;
            events.push(event(sequence, kind, request, target.as_bytes()));
        }
    }
    let writes = (1..=COOKIE_WRITES)
        .map(|write| cookie_write(b"sid", &format!("value-{write}"), None))
        .chain([cookie_write(b"gid", "value", Some(&stack))]);
    for payload in writes {
        let sequence = events.len() as u64 + 1;
        events.push(event(sequence, "script_cookie", 0, &payload));
    }
    events.extend(socket_events(first, "9006", &segment, bytes));
    std::fs::write(root.join("events.jsonl"), lines(&events)).unwrap();
}

/// Stands in for the JavaScript analysis worker with one prepared answer to
/// each of its operations.
fn worker(directory: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let source = script();
    let whole = json!({"start": 0, "end": source.len()});
    let scopes: Vec<Value> =
        std::iter::once(json!({"id": 0, "parent_id": null, "range": whole, "kind": "program"}))
            .chain(
                (1..=2_000).map(
                    |id| json!({"id": id, "parent_id": 0, "range": whole, "kind": "function"}),
                ),
            )
            .collect();
    let facts = json!({"schema": "reb-javascript-source-facts-v2", "ok": true,
        "source_bytes": source.len(), "offset_unit": "utf-8-byte", "profile": "lexical-effects-v1",
        "coverage": {"status": "complete", "diagnostics": [], "frontiers": [], "analyzed_range": whole},
        "scopes": scopes, "bindings": [], "callables": [], "operations": [],
        "regions": [{"id": 0, "parent_id": null, "callable_id": null, "range": whole,
            "kind": "program", "entry_order": 0}]});
    let functions: Vec<Value> = source
        .match_indices('(')
        .map(|(at, _)| {
            json!({"kind": "function", "anchor_byte": at, "start": at, "end": at + 3,
            "definition_start": at, "unsupported": null,
            "bindings": if at == 12 {
                json!([{"global": true, "segments": ["run"], "text": "run"}])
            } else {
                json!([])
            }})
        })
        .collect();
    let index = json!({"schema": "reb-invocation-site-index-v1", "ok": true, "error": null,
        "source_bytes": source.len(),
        "index": {"source_bytes": source.len(), "functions": functions, "initializers": []}});
    let derived = json!({"schema": "reb-deobfuscator-worker-v1", "ok": true, "parsed": true,
        "derived_source": source, "transformations": [], "transformations_truncated": false,
        "assumptions": []});
    for (name, answer) in [("facts", facts), ("index", index), ("derived", derived)] {
        std::fs::write(directory.join(name), answer.to_string()).unwrap();
    }
    let worker = directory.join("worker");
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\ncase \"$(/bin/cat)\" in\n*'\"operation\":\"source_facts\"'*) answer=facts ;;\n*'\"operation\":\"invocation_site_index\"'*) answer=index ;;\n*) answer=derived ;;\nesac\nexec /bin/cat '{}'/$answer\n",
            directory.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    worker
}

/// What a read is asked. `None` when this store has nothing to ask it for, as
/// the comment beside it says.
fn ask(name: &str) -> Option<Value> {
    Some(match name {
        "get_artifact_map" => json!({"artifact_id": MAP}),
        "get_artifact_text" => json!({"artifact_id": SCRIPT}),
        "get_deobfuscation" => json!({"artifact_id": SCRIPT, "mode": "derived"}),
        "get_cookie_provenance" => json!({"session_id": "1", "name": "sid"}),
        "get_flow_graph" => json!({"session_id": "1"}),
        "get_flow_graph_paths" => json!({"session_id": "1", "process_id": 7, "request_id": "1"}),
        "get_origin_trace" => json!({"request_id": "1"}),
        "get_request_headers" | "get_request_cookies" => {
            json!({"session_id": "1", "request_id": "1"})
        }
        "resolve_js_invocation_site" => {
            json!({"session_id": "1", "artifact_id": SCRIPT, "name": "run"})
        }
        "get_source_format" | "get_source_facts" => {
            json!({"session_id": "1", "artifact_id": SCRIPT})
        }
        "list_source_fact_rows" => {
            json!({"session_id": "1", "artifact_id": SCRIPT, "table": "scopes"})
        }
        "get_wasm_functions" | "get_wasm_identification" | "inspect_wasm" => {
            json!({"artifact_id": BUILD})
        }
        "get_wasm_annotations" => json!({"artifact_id": BUILD, "filter": "unnamed"}),
        "get_wasm_function_graph" => json!({"artifact_id": BUILD, "function": 0}),
        "get_wasm_pseudocode" => json!({"artifact_id": BUILD, "function": 0, "view": "text"}),
        "get_wasm_value_flow" => json!({"artifact_id": BUILD, "function": 0, "local": 0}),
        "get_wasm_call_sites" => json!({"artifact_id": BUILD, "function": 1}),
        "get_wasm_module_diff" => {
            json!({"artifact_id": BUILD, "compare_artifact_id": NEXT_BUILD})
        }
        "get_websocket" | "get_websocket_messages" => {
            json!({"session_id": "1", "request_id": SOCKET.to_string()})
        }
        "get_websocket_message" => {
            json!({"session_id": "1", "request_id": SOCKET.to_string(),
                "direction": "received", "number": MESSAGES.to_string()})
        }
        "get_xrefs" => json!({"kind": "artifact", "session_id": "1", "artifact_id": SCRIPT}),
        "search_artifact_text" => json!({"q": "function"}),
        "search_wasm_inspection" => json!({"artifact_id": BUILD, "q": "local"}),
        "wait_for_events" => json!({"timeout_ms": 1, "after": "0"}),
        "get_session_context"
        | "get_session_summary"
        | "get_session_completeness"
        | "get_health"
        | "get_decoder_state"
        | "get_api_collection"
        | "get_analyst_workspace"
        | "get_analyst_runner"
        | "get_events"
        | "get_requests"
        | "get_backend_map"
        | "list_recording_streams"
        | "export_requests_har"
        | "get_artifacts"
        | "get_vm_analysis"
        | "get_vm_opcode_workspace"
        | "get_vm_host_links"
        | "get_wasm_runs"
        | "get_native_debugger"
        | "get_native_console"
        | "get_native_console_document_start"
        | "get_live_wasm"
        | "get_analysis_catalog"
        | "get_vm_debugger"
        | "get_owned_opcode_experiments"
        | "get_js_invocation_sites" => json!({}),
        "compare_float32" => {
            let side = json!({"representation": "float32-le", "channels": 1, "frames": 1,
                "source": {"kind": "bits", "words": ["3f800000"]}});
            json!({"body": {"protocol_version": 1, "input": side, "reference": side,
                "tolerances": {"absolute": 0, "relative": 0, "ulps": 1},
                "detail": {"start": 0, "limit": 1}}})
        }
        // A recording folder. tests/http/recording.rs reads one.
        "get_recording_functions"
        | "get_recording_steps"
        | "get_recording_site_executions"
        | "get_recording_dispatchers"
        | "get_recording_function_source"
        | "get_recording_values"
        | "locate_recording_event" => return None,
        // The states of a followed replay. tests/http/vm_states.rs reads one.
        "get_vm_states" | "get_vm_machine" | "get_vm_program" | "get_vm_steps" | "get_vm_state"
        | "get_vm_value" | "trace_vm_value" | "get_vm_pictures" => return None,
        // The browser of a live session.
        "get_browser_tabs" | "get_browser_snapshot" | "get_browser_screenshot" => {
            return None;
        }
        // A signal profile, a request stack, a kept run of a Wasm function and
        // a run of the owned fixture. Each is one bounded record.
        "get_request_signal_profile"
        | "get_request_stack"
        | "get_wasm_run_memory"
        | "get_vm_debugger_trace" => return None,
        // Documents the caller sends.
        "validate_evidence_package"
        | "export_evidence_package"
        | "compare_evidence_packages"
        | "vm_pack_apply"
        | "vm_pack_compare" => return None,
        _ => panic!("{name} is a new read: say here what to ask it"),
    })
}

/// How many rows a list must hold over all pages of its read.
enum Total {
    Is(usize),
    /// What the answer itself says it holds.
    Said(&'static str),
    /// The rows of the unpaged answer over HTTP.
    Http,
}
use Total::{Http, Is, Said};

/// The lists each paged read is walked for, by JSON pointer.
fn lists(name: &str) -> &'static [(&'static str, Total)] {
    match name {
        "get_events" | "wait_for_events" => &[("/events", Is(EVENTS))],
        "get_artifacts" => &[("/artifacts", Is(ARTIFACTS))],
        "get_requests" => &[("/requests", Is(REQUESTS as usize + 1))],
        "export_requests_har" => &[("/log/entries", Is(REQUESTS as usize + 1))],
        "get_websocket_messages" => &[("/messages", Is(MESSAGES + 1))],
        "get_flow_graph" => &[
            ("/nodes", Said("/node_count")),
            ("/edges", Said("/edge_count")),
        ],
        "get_cookie_provenance" => &[("/script", Is(COOKIE_WRITES as usize))],
        "get_wasm_functions" => &[("/functions", Is(FUNCTIONS + 1))],
        "get_wasm_annotations" => &[("/rows", Is(FUNCTIONS + 1))],
        "get_wasm_function_graph" => &[("/blocks", Http), ("/edges", Http), ("/rows", Http)],
        "get_wasm_pseudocode" => &[("/text", Said("/line_count"))],
        "get_wasm_module_diff" => &[("/rows", Said("/row_window/total_rows"))],
        "inspect_wasm" => &[("/rows", Said("/row_window/total_rows"))],
        "get_wasm_value_flow" => &[
            ("/nodes", Said("/node_count")),
            ("/sources/items", Said("/sources/count")),
            ("/sinks/items", Said("/sinks/count")),
        ],
        "get_vm_analysis" => &[("/results", Http)],
        "get_xrefs" => &[("/pages/out/rows", Said("/counts/out/total"))],
        "list_source_fact_rows" => &[("/rows", Said("/total"))],
        "search_artifact_text" | "search_wasm_inspection" => {
            &[("/matches", Said("/total_matches"))]
        }
        _ => &[],
    }
}

/// Reads this store makes larger than one answer, so that a smaller store
/// cannot pass here without a second page. The second list is of full access.
const LARGE: [&str; 15] = [
    "get_artifacts",
    "get_backend_map",
    "get_cookie_provenance",
    "get_events",
    "get_flow_graph",
    "get_requests",
    "get_wasm_annotations",
    "get_wasm_function_graph",
    "get_wasm_functions",
    "get_wasm_module_diff",
    "get_wasm_value_flow",
    "get_websocket_messages",
    "get_xrefs",
    "inspect_wasm",
    "wait_for_events",
];
const LARGE_AT_FULL: [&str; 10] = [
    "export_requests_har",
    "get_artifact_text",
    "get_deobfuscation",
    "get_source_format",
    "get_vm_analysis",
    "get_wasm_pseudocode",
    "get_websocket_message",
    "list_source_fact_rows",
    "search_artifact_text",
    "search_wasm_inspection",
];

struct Reader {
    mcp: Mcp,
    answers: usize,
}

impl Reader {
    fn call(&mut self, tool: &str, arguments: &Value) -> Result<Value, String> {
        let answer = self
            .mcp
            .request("tools/call", json!({"name": tool, "arguments": arguments}));
        self.answers += 1;
        assert!(answer["result"].is_object(), "{tool} {arguments}: {answer}");
        let text = tool_text(&answer);
        assert!(text.len() <= LIMIT, "{tool} answered {} bytes", text.len());
        if answer["result"]["isError"] == true {
            return Err(format!("{arguments}: {text}"));
        }
        Ok(serde_json::from_str(text).unwrap())
    }

    /// The list, object or text at `pointer` of an answer, part by part.
    fn part(&mut self, tool: &str, arguments: &Value, pointer: &str) -> Value {
        let mut arguments = arguments.clone();
        arguments["part"] = json!(format!("{pointer}@0"));
        let (mut rows, mut entries, mut text) = (Vec::new(), Map::new(), String::new());
        loop {
            let answer = self.call(tool, &arguments).unwrap();
            assert_eq!(answer["mcp_projection"], "part", "{tool}: {answer}");
            if let Some(read) = answer["rows"].as_array() {
                for row in read {
                    rows.push(self.whole(tool, &arguments, row));
                }
            } else if let Some(read) = answer["entries"].as_object() {
                for (name, entry) in read {
                    entries.insert(name.clone(), self.whole(tool, &arguments, entry));
                }
            } else {
                text.push_str(answer["text"].as_str().unwrap());
            }
            if !answer["next_part"].is_null() {
                assert_ne!(answer["returned"], 0, "{tool} makes no progress: {answer}");
                arguments["part"] = answer["next_part"].clone();
                continue;
            }
            let (held, value) = if answer["rows"].is_array() {
                (rows.len(), Value::Array(rows))
            } else if answer["entries"].is_object() {
                (entries.len(), Value::Object(entries))
            } else {
                (text.len(), Value::String(text))
            };
            assert_eq!(answer["total"], held, "{tool} {pointer}");
            return value;
        }
    }

    /// `value` with everything cut from it read in.
    fn whole(&mut self, tool: &str, arguments: &Value, value: &Value) -> Value {
        match value {
            Value::Object(fields) => {
                // The missing parts of a HAR entry have a name of their own in `part`.
                let part = fields.get("part").and_then(Value::as_str);
                if let Some((pointer, _)) = part.and_then(|part| part.rsplit_once('@')) {
                    return self.part(tool, arguments, pointer);
                }
                for cut in ["rows", "entries", "text"] {
                    let held = ["count", "keys", "bytes"]
                        .iter()
                        .any(|key| fields.contains_key(*key));
                    assert!(
                        !(held && fields.len() == 2 && fields.contains_key(cut)),
                        "{tool} cut without a part: {value}"
                    );
                }
                fields
                    .iter()
                    .map(|(name, field)| (name.clone(), self.whole(tool, arguments, field)))
                    .collect()
            }
            Value::Array(items) => items
                .iter()
                .map(|item| self.whole(tool, arguments, item))
                .collect(),
            other => other.clone(),
        }
    }

    /// Every page of a read, whole, to the one that names no next page.
    fn pages(&mut self, tool: &str, mut arguments: Value) -> Result<Vec<Value>, String> {
        let mut pages = Vec::new();
        loop {
            let mut answer = self.call(tool, &arguments)?;
            let page = answer
                .as_object_mut()
                .and_then(|fields| fields.remove("mcp_page"))
                .unwrap_or_default();
            if answer["mcp_projection"] == "structural_summary" {
                assert!(
                    answer["next_step"]
                        .as_str()
                        .is_some_and(|step| !step.is_empty())
                        && answer["arguments"].is_object(),
                    "{tool} answered a summary without a next step: {answer}"
                );
                let read = answer["arguments"].clone();
                answer = if answer["document"].is_null() {
                    self.part(tool, &read, "")
                } else {
                    self.whole(tool, &read, &answer["document"])
                };
            }
            pages.push(answer);
            if page["next"].is_null() {
                return Ok(pages);
            }
            assert!(
                pages.len() < 1_000 && page["next"] != arguments,
                "{tool}: {page}"
            );
            arguments = page["next"].clone();
        }
    }
}

/// The rows of a list, or the lines of a text list. `None` when this level
/// withholds it, which the answer says in its place.
fn rows(document: &Value, pointer: &str) -> Option<Vec<String>> {
    match document.pointer(pointer)? {
        Value::Array(items) => Some(items.iter().map(Value::to_string).collect()),
        Value::String(text) => Some(text.lines().map(str::to_owned).collect()),
        withheld => {
            assert!(withheld["omitted"].is_string(), "{pointer} is no list");
            None
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn every_read_of_a_large_session_can_be_walked_to_its_last_row() {
    let spec = specification();
    let workers = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--deobfuscator".into(),
        worker(workers.path()).display().to_string(),
    ]);
    store(&server);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut wrong = Vec::new();
    for level in ["read-only", "full"] {
        let mut reader = Reader {
            mcp: at_level(&server, level),
            answers: 0,
        };
        let mut large = Vec::new();
        for name in tool_names(&reader.mcp.request("tools/list", json!({}))) {
            if name == "start_live_session" {
                continue;
            }
            let (method, path, definition) = operation(&spec, &name);
            // Bytes have no rows, and at full access a POST is an action.
            if definition["responses"]["200"]["content"]["application/json"].is_null()
                || (method == "post" && level == "full")
            {
                continue;
            }
            let Some(arguments) = ask(&name) else {
                continue;
            };
            reader.answers = 0;
            let pages = match reader.pages(&name, arguments.clone()) {
                Ok(pages) => pages,
                Err(error) => {
                    wrong.push(format!("{level} {name} {error}"));
                    continue;
                }
            };
            if reader.answers > 1 {
                large.push(name.clone());
            }
            let query = arguments.as_object().unwrap().iter().map(|(name, value)| {
                (
                    name.clone(),
                    value.as_str().map_or(value.to_string(), str::to_owned),
                )
            });
            let mut direct = Value::Null;
            if method == "get" {
                let route = format!("{}{path}", server.url.trim_end_matches('/'));
                let answer = client.get(route).query(&query.collect::<Vec<_>>());
                direct = answer.send().await.unwrap().json().await.unwrap();
            }
            for (pointer, expected) in lists(&name) {
                let walked: Option<Vec<_>> = pages.iter().map(|page| rows(page, pointer)).collect();
                let Some(walked) = walked.map(|pages| pages.concat()) else {
                    continue;
                };
                let whole = rows(&direct, pointer).unwrap_or_default();
                let total = match expected {
                    Is(total) => *total,
                    Said(field) => pages[0].pointer(field).unwrap().as_u64().unwrap() as usize,
                    Http => whole.len(),
                };
                if walked.len() != total || total == 0 {
                    wrong.push(format!(
                        "{level} {name} {pointer} {} of {total}",
                        walked.len()
                    ));
                } else if matches!(expected, Http) && level == "full" && walked != whole {
                    wrong.push(format!("{level} {name} {pointer} differs from HTTP"));
                }
            }
            // A cut answer read in parts is the HTTP answer, all of it.
            let cut = definition["x-reb-mcp-page"].is_null() && reader.answers > 1;
            if level == "full" && cut && pages[0] != direct {
                wrong.push(format!("{level} {name} differs from HTTP"));
            }
        }
        let full = if level == "full" {
            &LARGE_AT_FULL[..]
        } else {
            &[]
        };
        for name in LARGE.iter().chain(full) {
            if !large.iter().any(|read| read == name) {
                wrong.push(format!("{level} {name} fits one answer"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
