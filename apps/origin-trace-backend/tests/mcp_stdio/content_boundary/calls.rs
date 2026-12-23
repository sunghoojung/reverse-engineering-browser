//! The calls the walk makes. Arguments come from each tool's own input
//! schema, so a new operation or parameter is called without a change here;
//! only request bodies and combinations a schema cannot say are written out.
use super::sockets::SOCKET;
use super::store::{self, BYTECODE, COOKIE, MODULE, REBUILT_MODULE, REQUEST, SCRIPT};
use crate::support::{Server, repo_path};
use serde_json::{Map, Value, json};

/// What the planted store offers a caller, and what one read learned.
pub(super) struct Planted {
    pub(super) artifacts: Vec<Value>,
    /// Function and byte offset of each instruction of the module.
    instructions: Vec<(u32, u64)>,
    empty_analysis: Value,
}

impl Planted {
    pub(super) fn read(server: &Server) -> Self {
        let root = server._root.path().join("artifacts");
        let manifest = std::fs::read_to_string(root.join("manifest.jsonl")).unwrap();
        let artifacts = manifest
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect::<Vec<Value>>();
        let module = artifacts
            .iter()
            .find(|artifact| artifact["artifact_id"] == MODULE)
            .unwrap();
        let bytes = std::fs::read(root.join(module["content_path"].as_str().unwrap())).unwrap();
        // Function 0 is the import.
        let mut function = 0;
        let mut instructions = Vec::new();
        for payload in wasmparser::Parser::new(0).parse_all(&bytes) {
            if let wasmparser::Payload::CodeSectionEntry(body) = payload.unwrap() {
                function += 1;
                for operator in body
                    .get_operators_reader()
                    .unwrap()
                    .into_iter_with_offsets()
                {
                    instructions.push((function, operator.unwrap().1 as u64));
                }
            }
        }
        let empty = tempfile::tempdir().unwrap();
        for file in ["manifest.jsonl", "events.jsonl"] {
            std::fs::write(empty.path().join(file), "").unwrap();
        }
        let events = empty.path().join("events.jsonl");
        let empty_analysis = origin_trace_backend::vm::store(empty.path(), &events).unwrap();
        Self {
            artifacts,
            instructions,
            empty_analysis,
        }
    }

    pub(super) fn artifact(&self, id: &str) -> &Value {
        self.artifacts
            .iter()
            .find(|artifact| artifact["artifact_id"] == id)
            .unwrap()
    }

    fn ids(&self) -> Vec<Value> {
        self.artifacts
            .iter()
            .map(|artifact| artifact["artifact_id"].clone())
            .collect()
    }

    /// Values for one parameter: by its name where the store decides them, and
    /// by its schema otherwise.
    fn values(&self, name: &str, schema: &Value) -> Vec<Value> {
        let greet = store::script().find("greet(name)").unwrap();
        let known = match name {
            "artifact_id" => self.ids(),
            "compare_artifact_id" => vec![json!(MODULE), json!(REBUILT_MODULE), json!("22")],
            "request_id" => vec![json!(REQUEST), json!(SOCKET)],
            "process_id" | "root_process_id" => vec![json!(7)],
            "session_id" | "sequence_number" | "root_sequence_number" => vec![json!(1)],
            "stream" => vec![json!(1), json!(2)],
            "function" => vec![json!(0), json!(1), json!(2), json!(3)],
            "name" => vec![json!(COOKIE), json!("window.greet")],
            "byte_offset" => vec![json!(0), json!(greet)],
            "sections" => ["custom", "import", "global", "data", "code"]
                .map(Value::from)
                .to_vec(),
            "sha256" => vec![self.artifact(MODULE)["sha256"].clone()],
            "timeout_ms" | "budget_ms" => vec![json!(1)],
            // The whole answer, read as a part of itself.
            "part" => vec![json!("@0")],
            "domain" | "host" => vec![json!("owned.test")],
            _ => Vec::new(),
        };
        if !known.is_empty() {
            return known
                .into_iter()
                .map(|value| typed(value, schema))
                .collect();
        }
        if let Some(values) = schema["enum"].as_array() {
            return values.clone();
        }
        if schema["type"] == "boolean" {
            return vec![json!(true), json!(false)];
        }
        vec![
            typed(json!(0), schema),
            typed(json!(1), schema),
            typed(json!(40), schema),
        ]
    }

    /// Every combination of the required parameters of `tool`, then each value
    /// of each optional one on its own beside them.
    pub(super) fn arguments(&self, tool: &Value) -> (Vec<Value>, Vec<(String, Value)>) {
        let schema = &tool["inputSchema"];
        let required = schema["required"].as_array().cloned().unwrap_or_default();
        let mut base = vec![Map::new()];
        let mut optional = Vec::new();
        for (name, parameter) in schema["properties"].as_object().into_iter().flatten() {
            if name == "If-None-Match" {
                continue;
            }
            let values = self.values(name, parameter);
            // A waiting read is always told how long: its default is long.
            if name != "timeout_ms" && !required.iter().any(|required| required == name) {
                optional.extend(values.into_iter().map(|value| (name.clone(), value)));
                continue;
            }
            base = base
                .iter()
                .flat_map(|chosen| {
                    values.iter().map(move |value| {
                        let mut chosen = chosen.clone();
                        chosen.insert(name.clone(), value.clone());
                        chosen
                    })
                })
                .collect();
        }
        (base.into_iter().map(Value::Object).collect(), optional)
    }

    /// Parameters that only answer together, which a schema does not say.
    pub(super) fn combinations(&self, tool: &str) -> Vec<Value> {
        match tool {
            "get_wasm_value_flow" => self
                .instructions
                .iter()
                .flat_map(|(function, offset)| {
                    ["backward", "forward"].map(|direction| {
                        json!({"artifact_id": MODULE, "function": function, "offset": offset,
                            "direction": direction, "interprocedural": true})
                    })
                })
                .collect(),
            // A function or a byte in it, never both or neither.
            "get_wasm_pseudocode" => self
                .instructions
                .iter()
                .flat_map(|(function, offset)| {
                    [
                        ("function", json!(function)),
                        ("byte_offset", json!(offset)),
                    ]
                })
                .flat_map(|(place, value)| {
                    let whole = json!({"artifact_id": MODULE, place: value});
                    let mut text = whole.clone();
                    text["view"] = json!("text");
                    [whole, text]
                })
                .collect(),
            "get_flow_graph_paths" => vec![
                json!({"session_id": "1", "node": 0}),
                json!({"session_id": "1", "node": 1}),
                json!({"session_id": "1", "process_id": 7, "request_id": REQUEST}),
            ],
            "get_request_stack" => vec![
                json!({"process_id": 7, "request_id": REQUEST}),
                json!({"process_id": 7, "session_id": "1", "request_id": REQUEST}),
            ],
            "get_source_facts" => vec![json!({"session_id": "1", "artifact_id": SCRIPT,
                "region_start_byte": "0", "region_end_byte": "400"})],
            "get_recording_site_executions" => self
                .instructions
                .iter()
                .map(|(function, offset)| {
                    json!({"stream": "1", "kind": "wasm", "id": "1",
                        "function": function.to_string(), "offset": offset.to_string()})
                })
                .collect(),
            "get_recording_dispatchers" => self
                .instructions
                .iter()
                .flat_map(|(function, offset)| {
                    ["full", "compact"].map(|format| {
                        json!({"stream": "1", "kind": "wasm", "id": "1",
                            "function": function.to_string(), "offset": offset.to_string(),
                            "format": format, "limit": "2"})
                    })
                })
                .collect(),
            "get_recording_values" => vec![json!({"stream": "1", "replay": "1"})],
            "locate_recording_event" => {
                vec![json!({"stream": "1", "process_id": "7", "sequence": "12"})]
            }
            "resolve_js_invocation_site" => {
                let source = store::script();
                let mut calls = ["window.greet", "greet", "run", "lookup", "missing"]
                    .map(|name| json!({"session_id": "1", "artifact_id": SCRIPT, "name": name}))
                    .to_vec();
                calls.extend(source.match_indices("function ").map(|(offset, _)| {
                    json!({"session_id": "1", "artifact_id": SCRIPT,
                        "byte_offset": offset.to_string()})
                }));
                calls.push(json!({"session_id": "1", "artifact_id": "11", "byte_offset": "0"}));
                calls
            }
            "get_origin_trace" | "get_vm_analysis" => vec![json!({"session_id": "1",
                "request_id": REQUEST, "root_process_id": 7, "root_sequence_number": "1"})],
            "get_xrefs" => {
                let mut calls = vec![
                    json!({"kind": "request", "session_id": "1", "process_id": 7,
                    "sequence_number": "1", "request_id": REQUEST}),
                ];
                // The script calls come after the network records.
                calls.extend((1..32).map(|sequence| {
                    json!({"kind": "api", "session_id": "1", "process_id": 7,
                        "sequence_number": sequence.to_string()})
                }));
                calls.extend(self.artifacts.iter().map(|artifact| {
                    json!({"kind": "artifact", "session_id": "1",
                        "artifact_id": artifact["artifact_id"], "sha256": artifact["sha256"]})
                }));
                calls
            }
            _ => Vec::new(),
        }
    }

    /// Bodies for one tool that takes one. `answers` holds what the walk was
    /// already answered, for a tool that reads another tool's document.
    pub(super) fn bodies(&self, tool: &str, package: &Value) -> Option<Vec<Value>> {
        let sha = &self.artifact(MODULE)["sha256"];
        let fixture = |name: &str| -> Value {
            let path = repo_path("tools/fixtures/vm-analysis-packs").join(name);
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        Some(match tool {
            "analyst_action" => {
                let run = |selected: Value| {
                    json!({"action": "run_local_analyst_script", "protocol_version": 2, "run_id": 1,
                        "script_id": 1, "library_generation": 1, "source": ANALYST_SCRIPT,
                        "variables": {}, "evidence": {"events": [], "artifacts": [],
                            "trace_edges": [], "signal_profiles": [], "vm_analysis": null,
                            "selected_artifact": selected, "summary": {}},
                        "confirmed": true, "confirmed_sensitive": true})
                };
                let mut bodies = vec![
                    run(Value::Null),
                    stale(analyst_draft("clean")),
                    json!({"action": "set_wasm_function_name", "sha256": sha, "function": 1,
                        "name": "builder"}),
                ];
                bodies.extend([SCRIPT, MODULE, BYTECODE].map(|id| {
                    run(json!({"artifact_id": id, "sha256": self.artifact(id)["sha256"]}))
                }));
                bodies
            }
            "browser_action" | "session_action" => vec![json!({"action": "reload"})],
            "capture_action" => vec![json!({"action": "stop"})],
            "compare_evidence_packages" => vec![json!({"left": package, "right": package,
                "normalization_profile": "reb-declared-metadata-v1",
                "facets": ["artifacts", "events", "relationships"]})],
            "compare_float32" => {
                let caller = json!({"kind": "bits", "words": ["3f800000", "40000000"]});
                let mut bodies = vec![float32(&caller, 2, None)];
                for artifact in &self.artifacts {
                    let bytes = artifact["byte_size"].as_u64().unwrap();
                    let source = json!({"kind": "artifact", "session_id": "1",
                        "artifact_id": artifact["artifact_id"], "sha256": artifact["sha256"],
                        "byte_length": bytes});
                    let frames = (bytes / 4).max(1);
                    bodies.push(float32(&source, frames, None));
                    bodies.push(float32(&caller, 2, Some((&source, frames))));
                }
                bodies
            }
            "decoder_action" => vec![json!({"action": "transform", "protocol_version": 1,
                "operation_id": 1, "operation": "hex-encode", "input_base64": "aGVsbG8="})],
            "export_evidence_package" => vec![self.selection()],
            "js_invocation_site_action" => vec![
                json!({"action": "add", "session_id": "1", "artifact_id": SCRIPT,
                    "name": "window.greet"}),
                json!({"action": "add", "session_id": "1", "artifact_id": SCRIPT,
                    "byte_offset": store::script().find("decode()").unwrap()}),
                json!({"action": "add", "session_id": "1", "artifact_id": "11", "byte_offset": 0}),
            ],
            "live_wasm_action" => vec![json!({"action": "read_memory", "confirmed": true,
                "instance_id": "1", "document_token_high": "0", "document_token_low": "1",
                "document_epoch": "1", "memory": "memory", "offset": 0, "length": 64})],
            "native_console_action" => vec![json!({"action": "stop", "session_id": null})],
            "native_debugger_action" => {
                vec![json!({"action": "select_document", "target_id": "1", "confirm_pause": true})]
            }
            "post_graph_layout" => {
                vec![json!({"graphs": [{"nodes": [[64, 24], [64, 24]], "edges": [[0, 1]]}]})]
            }
            "replace_api_collection" => vec![stale(collection_draft("clean"))],
            "run_owned_opcode_experiment" => {
                vec![json!({"command_id": "walk", "fixture": "register",
                "workspace_digest": sha, "source_artifact_sha256": self.artifact(SCRIPT)["sha256"],
                "interpreter_artifact_id": SCRIPT, "finding_id": "none", "opcode": 2,
                "effect_id": "none", "inputs": {"left": "7", "right": "5"},
                "expected": {"operation": "add_modulo_2_64", "value": "12", "next_pc": "3",
                    "branch_taken": null}})]
            }
            "validate_evidence_package" => vec![package.clone()],
            "vm_debugger_action" => {
                vec![json!({"action": "create", "command_id": "walk", "fixture": "stack"})]
            }
            "vm_pack_apply" => vec![json!({"analysis": self.empty_analysis,
                "pack": serde_json::from_str::<Value>(
                    include_str!("../../../assets/anti-bot-pack-v1.json")).unwrap()})],
            "vm_pack_compare" => vec![json!({"pack": fixture("pack.json"),
                "left": fixture("build-a.workspace.json"), "left_artifact": "1",
                "right": fixture("build-b.workspace.json"), "right_artifact": "1"})],
            "wasm_annotation_action" => vec![
                json!({"action": "set_wasm_annotations", "sha256": sha, "entries": [
                    {"function": 2, "name": "fill_words", "comment": "Writes five words."}]}),
                json!({"action": "carry_wasm_annotations", "artifact_id": MODULE,
                    "compare_artifact_id": REBUILT_MODULE, "dry_run": true}),
            ],
            _ => return None,
        })
    }

    /// An export selection of the whole store, without the two kinds a package
    /// refuses: runtime buffers and compile errors.
    pub(super) fn selection(&self) -> Value {
        let packaged = self.artifacts.iter().filter(|artifact| {
            artifact["kind"] != "bytecode_buffer" && artifact["kind"] != "wasm_error"
        });
        let artifacts = packaged
            .map(|artifact| json!({"session_id": "1", "artifact_id": artifact["artifact_id"]}));
        let events = (1..=10).map(|sequence| {
            json!({"session_id": "1", "process_id": 7, "sequence_number": sequence.to_string()})
        });
        json!({"protocol_version": 1, "selection": {"events": events.collect::<Vec<_>>(),
            "artifacts": artifacts.collect::<Vec<_>>()}})
    }
}

/// Returns whatever a script can reach without a selected artifact.
const ANALYST_SCRIPT: &str = "return {events: WB.Node.Evidence.events(), selected: WB.Node.Evidence.selectedArtifact(), keys: Object.keys(WB.Node)};";

pub(super) fn float32(source: &Value, frames: u64, reference: Option<(&Value, u64)>) -> Value {
    let sample = |source: &Value, frames: u64| json!({"representation": "float32-le", "channels": 1, "frames": frames, "source": source});
    json!({"protocol_version": 1, "input": sample(source, frames),
        "reference": reference.map(|(source, frames)| sample(source, frames)),
        "tolerances": {"absolute": 0, "relative": 0, "ulps": 0},
        "detail": {"start": 0, "limit": 256}})
}

/// A draft request that holds `text` everywhere a researcher could paste it.
pub(super) fn collection_draft(text: &str) -> Value {
    let variables = json!([{"name": "token", "value": text}]);
    json!({"action": "replace_api_collection", "expected_generation": 0,
        "folders": [{"id": 1, "name": "API Collection", "parent_id": null, "variables": variables}],
        "requests": [{"id": 1, "folder_id": 1, "name": "Collect", "url": "https://owned.test/collect",
            "method": "POST", "headers": variables, "body": format!("token={text}"),
            "timeout_ms": 1000, "variables": variables}]})
}

pub(super) fn analyst_draft(text: &str) -> Value {
    json!({"action": "replace_local_analyst_workspace", "expected_generation": 0,
        "folders": [{"id": 1, "name": "Analyst Workspace", "parent_id": null}],
        "files": [
            {"id": 1, "folder_id": 1, "name": "Read", "kind": "analyst-script",
                "language": "javascript", "content": ANALYST_SCRIPT},
            {"id": 2, "folder_id": 1, "name": "Notes", "kind": "scratchpad", "language": "text",
                "content": text}]})
}

/// The same write against a draft that has moved on: it changes nothing, so
/// the planted draft stays for the next reader.
fn stale(mut body: Value) -> Value {
    body["expected_generation"] = json!(900);
    body
}

/// `value` as the JSON type the parameter takes.
fn typed(value: Value, schema: &Value) -> Value {
    match (schema["type"].as_str(), &value) {
        (Some("integer" | "number"), Value::String(text)) => {
            text.parse::<u64>().map_or(value.clone(), Value::from)
        }
        (Some("string"), Value::Number(number)) => json!(number.to_string()),
        _ => value,
    }
}
