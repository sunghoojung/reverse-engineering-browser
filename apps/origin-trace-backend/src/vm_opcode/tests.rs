//! Tests of the opcode workspace document. Shared store, fixture and module
//! builders live here; each child module holds the tests of one topic.
use super::*;
use super::{
    gate::gate_handlers,
    snapshots::{captured_module_preview, snapshots},
    static_handlers::static_handlers,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::PathBuf};

mod claim_gate;
mod classifier_budget;
mod javascript;
mod samples;
mod wasm_ranking;
mod wasm_tables;
mod wasm_workspace;

/// Static handler extraction with the same JavaScript classification
/// that `analyze` records for the whole source.
fn classified_handlers(
    source: &str,
    start: usize,
    end: usize,
) -> (Vec<Value>, String, Vec<String>) {
    let roles = vm::dispatch_roles("javascript", source.as_bytes()).expect("roles");
    let (handlers, model, mut unknowns) = static_handlers(source, start, end);
    let gated = gate_handlers(source, start, end, handlers, &roles);
    unknowns.extend(gated.unknowns);
    unknowns.sort();
    unknowns.dedup();
    (gated.handlers, model, unknowns)
}

fn fixture(name: &str) -> String {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/vm-dynamic-debug")
            .join(name),
    )
    .expect("VM fixture")
}

fn event(opcode: u32) -> Value {
    let mut payload = vec![0u8; 128];
    payload[0..2].copy_from_slice(&1u16.to_le_bytes());
    payload[2..4].copy_from_slice(&128u16.to_le_bytes());
    payload[8..12].copy_from_slice(&opcode.to_le_bytes());
    // Native producers name the handler they selected; owned ones select the opcode.
    payload[12..16].copy_from_slice(&opcode.to_le_bytes());
    payload[24..32].copy_from_slice(&1u64.to_le_bytes());
    payload[32..40].copy_from_slice(&1u64.to_le_bytes());
    payload[40..48].copy_from_slice(&1u64.to_le_bytes());
    json!({
        "protocol_version":2,
        "session_id":"1",
        "sequence_number":"1",
        "process_id":1,
        "navigation_id":"1",
        "frame_id":"1",
        "artifact_id":"1",
        "request_id":"0",
        "category":"vm",
        "type":"vm_dispatch_sample",
        "payload":hex::encode(payload),
    })
}

/// Runs the shipped strict consumer on the document the store wrote, not a
/// hand-written fixture that could miss a backend/frontend bound.
fn assert_ui_accepts(root: &std::path::Path) {
    let ui = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../research-ui");
    let checked = std::process::Command::new("node")
        .args([
            "--eval",
            r#"
const fs = require('node:fs'), path = require('node:path');
// evidence_models.js and its parts, in the order index.html loads them.
const html = fs.readFileSync(path.join(process.argv[1], 'index.html'), 'utf8');
const model = [...html.matchAll(/<script src="(evidence_models(?:_[a-z0-9_]+)?\.js)"><\/script>/g)]
  .map(match => fs.readFileSync(path.join(process.argv[1], match[1]), 'utf8')).join('\n');
const validate = new Function(model + '\nreturn isVmOpcodeWorkspaceDocument;')();
const document = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
if (!validate(document)) throw new Error('Backend workspace rejected by shipped UI validator');
"#,
        ])
        .arg(ui)
        .arg(root.join("analysis/vm-opcode-workspace-v2.json"))
        .output()
        .expect("Node.js is required for the shipped UI contract regression");
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

fn analyze(source: &str, events: &[Value]) -> (tempfile::TempDir, Value, Value) {
    analyze_artifact_with_snapshot(source.as_bytes(), "javascript", events, None)
}

fn analyze_artifact(
    bytes: &[u8],
    kind: &str,
    events: &[Value],
) -> (tempfile::TempDir, Value, Value) {
    analyze_artifact_with_snapshot(bytes, kind, events, None)
}

fn analyze_with_snapshot(
    source: &str,
    events: &[Value],
    snapshot: Option<&[u8]>,
) -> (tempfile::TempDir, Value, Value) {
    analyze_artifact_with_snapshot(source.as_bytes(), "javascript", events, snapshot)
}

fn analyze_artifact_with_snapshot(
    bytes: &[u8],
    kind: &str,
    events: &[Value],
    snapshot: Option<&[u8]>,
) -> (tempfile::TempDir, Value, Value) {
    let root = tempfile::tempdir().expect("artifact store");
    fs::create_dir_all(root.path().join("blobs")).expect("blob directory");
    let hash = hex::encode(Sha256::digest(bytes));
    fs::write(root.path().join(format!("blobs/{hash}.bin")), bytes).expect("source blob");
    let artifact = json!({
        "protocol_version":1,
        "artifact_id":"1",
        "session_id":"1",
        "navigation_id":"1",
        "frame_id":"1",
        "parent_artifact_id":"0",
        "creator_event_id":"0",
        "execution_context_id":"1",
        "capture_origin": if kind == "wasm" { "webassembly_compile" } else { "dynamic_javascript" },
        "kind":kind,
        "url":"fixture://vm-dynamic-debug/source",
        "mime_type": if kind == "wasm" { "application/wasm" } else { "text/javascript" },
        "byte_size":bytes.len(),
        "sha256":hash,
        "sensitive":false,
        "content_path":format!("blobs/{hash}.bin"),
    });
    fs::write(
        root.path().join("manifest.jsonl"),
        format!(
            "{}\n",
            serde_json::to_string(&artifact).expect("manifest record")
        ),
    )
    .expect("manifest");
    if let Some(bytes) = snapshot {
        let hash = hex::encode(Sha256::digest(bytes));
        fs::write(root.path().join(format!("blobs/{hash}.bin")), bytes).unwrap();
        let mut snapshot = artifact.clone();
        snapshot["artifact_id"] = json!("2");
        snapshot["parent_artifact_id"] = json!("1");
        snapshot["capture_origin"] = json!("runtime_typed_array");
        snapshot["kind"] = json!("bytecode_buffer");
        snapshot["mime_type"] = json!("application/octet-stream");
        snapshot["byte_size"] = json!(bytes.len());
        snapshot["sha256"] = json!(hash);
        snapshot["content_path"] = json!(format!("blobs/{hash}.bin"));
        fs::write(
            root.path().join("manifest.jsonl"),
            format!("{artifact}\n{snapshot}\n"),
        )
        .unwrap();
    }
    let event_store = root.path().join("events.jsonl");
    let event_lines = events
        .iter()
        .map(|value| serde_json::to_string(value).expect("event record"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&event_store, event_lines).expect("event store");
    let analysis = crate::vm::store(root.path(), &event_store).expect("VM documents");
    let workspace: Value = serde_json::from_slice(
        &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json"))
            .expect("opcode workspace"),
    )
    .expect("workspace JSON");
    (root, analysis, workspace)
}

fn assert_schema(document: &Value) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .expect("opcode workspace schema");
    let validator = jsonschema::validator_for(&schema).expect("workspace validator");
    if let Err(error) = validator.validate(document) {
        panic!("workspace schema error: {error}");
    }
    let expected = document["document_digest"].clone();
    let mut unsigned = document.clone();
    unsigned
        .as_object_mut()
        .expect("workspace object")
        .remove("document_digest");
    assert_eq!(expected, vm::digest(&unsigned).expect("workspace digest"));
}

fn wasm_fixture(name: &str) -> Vec<u8> {
    let fixtures: Value = serde_json::from_str(&fixture("wasm-dispatch.json")).unwrap();
    hex::decode(fixtures[name].as_str().unwrap()).unwrap()
}

fn leb(mut value: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        bytes.push(byte);
        if value == 0 {
            return bytes;
        }
    }
}

fn wasm_section(id: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![id];
    out.extend(leb(body.len() as u32));
    out.extend(body);
    out
}

/// Authored module. `element_funcs` installs those function indexes in table 0.
fn wasm_module(bodies: &[&[u8]], element_funcs: Option<&[u32]>) -> Vec<u8> {
    let mut module = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    module.extend(wasm_section(1, &[0x01, 0x60, 0x00, 0x00]));
    let mut functions = leb(bodies.len() as u32);
    functions.extend(std::iter::repeat_n(0u8, bodies.len()));
    module.extend(wasm_section(3, &functions));
    if let Some(funcs) = element_funcs {
        let mut table = vec![0x01, 0x70, 0x00];
        table.extend(leb(funcs.len() as u32));
        module.extend(wasm_section(4, &table));
    }
    module.extend(wasm_section(5, &[0x01, 0x00, 0x01]));
    if let Some(funcs) = element_funcs {
        let mut element = vec![0x01, 0x00, 0x41, 0x00, 0x0b];
        element.extend(leb(funcs.len() as u32));
        for func in funcs {
            element.extend(leb(*func));
        }
        module.extend(wasm_section(9, &element));
    }
    let mut code = leb(bodies.len() as u32);
    for body in bodies {
        code.extend(leb(body.len() as u32));
        code.extend(*body);
    }
    module.extend(wasm_section(10, &code));
    module
}

fn br_table(selectors: u32) -> Vec<u8> {
    let mut bytes = vec![0x0e];
    bytes.extend(leb(selectors));
    bytes.extend(std::iter::repeat_n(0u8, selectors as usize + 1));
    bytes
}

fn ranked_dispatch_body(arms: u32, signals: bool) -> Vec<u8> {
    let mut body = vec![0x01, 0x01, 0x7f, 0x03, 0x40];
    if signals {
        body.extend([
            0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d, 0x00, 0x00, 0x1a,
        ]);
    }
    body.extend([0x41, 0x00]);
    body.extend(br_table(arms));
    body.extend([0x0b, 0x0b]);
    body
}

fn br_table_targets(targets: &[u32], default: u32) -> Vec<u8> {
    let mut bytes = vec![0x0e];
    bytes.extend(leb(targets.len() as u32));
    for target in targets {
        bytes.extend(leb(*target));
    }
    bytes.extend(leb(default));
    bytes
}

fn ranked_body_with_targets(targets: &[u32], default: u32, signals: bool) -> Vec<u8> {
    let mut body = vec![0x01, 0x01, 0x7f, 0x03, 0x40];
    if signals {
        body.extend([
            0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d, 0x00, 0x00, 0x1a,
        ]);
    }
    // Two nested blocks give label depths 0, 1, and 2 (the loop).
    body.extend([0x02, 0x40, 0x02, 0x40, 0x41, 0x00]);
    body.extend(br_table_targets(targets, default));
    body.extend([0x0b, 0x0b, 0x0b, 0x0b]);
    body
}

/// The workspace of an analyzed artifact that no runtime record names.
fn static_workspace(
    root: &std::path::Path,
    artifact: &Value,
    bytes: &[u8],
    result: &Value,
    roles: Option<&vm::dispatch_shape::Roles>,
    snapshots: &[Value],
) -> Option<Value> {
    let recovered = recover(bytes, result, roles)?;
    let snapshots = SnapshotArtifacts::new(snapshots.to_vec());
    facts::over(&[], |facts, again| {
        let evidence = Evidence {
            snapshots: &snapshots,
            facts,
            again,
            quiet: None,
            samples_recorded: false,
        };
        let workspace = workspace(root, artifact, bytes, result, roles, &recovered, evidence);
        Some(workspace.unwrap())
    })
}

/// The exact analysis-to-workspace path used by origin-trace-vm. The
/// returned meter is the same allocation shared by both stages.
fn pipeline_work(runtime: &str, bytes: &[u8]) -> (Value, Option<Value>, vm::dispatch_shape::Meter) {
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":if runtime == "javascript" {"dynamic_javascript"} else {"webassembly_compile"},"kind":if runtime == "javascript" {"javascript"} else {"wasm"},"url":"fixture://meter/source","mime_type":if runtime == "javascript" {"text/javascript"} else {"application/wasm"},"sha256":hex::encode(Sha256::digest(bytes)),"byte_size":bytes.len(),"sensitive":false});
    let (mut result, roles) = vm::analyze_with_roles(&artifact, bytes, &[]);
    let roles = roles.expect("classification roles");
    let root = tempfile::tempdir().unwrap();
    let mut workspace = static_workspace(root.path(), &artifact, bytes, &result, Some(&roles), &[]);
    vm::finish_classification(&mut result, workspace.as_mut(), &roles.meter);
    (result, workspace, roles.meter)
}

#[test]
#[ignore = "measurement driver; requires REB_CLASSIFIER_MEASURE_INPUTS"]
fn measure_classifier_pipeline() {
    let paths =
        std::fs::read_to_string(std::env::var("REB_CLASSIFIER_MEASURE_INPUTS").unwrap()).unwrap();
    for path in paths.lines() {
        let bytes = std::fs::read(path).unwrap();
        let runtime = if bytes.starts_with(b"\0asm") {
            "webassembly"
        } else {
            "javascript"
        };
        let start = std::time::Instant::now();
        let (result, workspace, meter) = pipeline_work(runtime, &bytes);
        println!(
            "MEASURE {}",
            json!({"path":path,"bytes":bytes.len(),"units":meter.used(),"peak":meter.peak(),"parser_peak_bytes":meter.parser_peak(),"parser_arena_bytes":if runtime == "javascript" {vm::dispatch_shape::javascript::parser_arena_bytes()} else {0},"exhausted":meter.exhausted(),"seconds":start.elapsed().as_secs_f64(),"handlers":workspace.as_ref().and_then(|w| w["handlers"].as_array()).map(|a| a.len()),"classification":result["frontend"]["dispatch_classification"]})
        );
    }
}
