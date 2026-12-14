//! VM analysis fixtures: artifacts and runtime events for the analyzer and
//! the schema check of its document.
use super::{assert_schema, jsonl, metadata_event, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) fn vm_artifact(root: &Path, source: &[u8], frame: &str) -> Value {
    let hash = hex::encode(Sha256::digest(source));
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    std::fs::write(root.join(format!("blobs/{hash}.bin")), source).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"2","frame_id":frame,"parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://synthetic.test/source.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        root.join("manifest.jsonl"),
        jsonl(std::slice::from_ref(&artifact)),
    )
    .unwrap();
    artifact
}

pub(crate) fn vm_event(category: &str, sequence: u64, process: u32, artifact: &str) -> Value {
    let mut event = metadata_event(sequence);
    event["navigation_id"] = json!("2");
    event["frame_id"] = json!("3");
    event["artifact_id"] = json!(artifact);
    event["process_id"] = json!(process);
    event["category"] = json!(category);
    event["type"] = json!(if category == "network" {
        "request_started"
    } else {
        "api_call"
    });
    event
}

pub(crate) fn assert_vm_document(document: &Value) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(document)
        .unwrap();
    let spec = specification();
    assert_schema(
        &spec,
        &spec["components"]["schemas"]["VmAnalysis"],
        document,
        "VM analysis",
    );
    let mut original = document.clone();
    let digest = original
        .as_object_mut()
        .unwrap()
        .remove("document_digest")
        .unwrap();
    assert_eq!(
        digest,
        hex::encode(Sha256::digest(
            origin_trace_backend::vm::canonical(&original).unwrap()
        ))
    );
}
