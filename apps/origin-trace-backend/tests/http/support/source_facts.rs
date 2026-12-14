//! Verified artifacts and the stand-in source facts worker.
use super::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) fn source_facts_document(source: &str) -> Value {
    json!({
        "schema":"reb-javascript-source-facts-v2", "ok":true,
        "source_bytes":source.len(), "offset_unit":"utf-8-byte", "profile":"lexical-effects-v1",
        "coverage":{"status":"complete","diagnostics":[],"frontiers":[],
            "analyzed_range":{"start":0,"end":source.len()}},
        "scopes":[{"id":0,"parent_id":null,"range":{"start":0,"end":source.len()},"kind":"program"}],
        "bindings":[], "callables":[],
        "regions":[{"id":0,"parent_id":null,"callable_id":null,"range":{"start":0,"end":source.len()},"kind":"program","entry_order":0}],
        "operations":[]
    })
}

/// A summary or rows response without `cached`, which only says whether
/// an earlier request already analyzed these bytes.
pub(crate) fn uncached(mut value: Value) -> Value {
    value.as_object_mut().unwrap().remove("cached");
    value
}

pub(crate) async fn source_fact_rows(server: &Server, query: &str, status: u16) -> Value {
    let route = "/api/source-facts/rows";
    let bytes = assert_contract_response(
        server
            .get(&format!("{route}?session_id=11&artifact_id=7{query}"))
            .await,
        "get",
        route,
        status,
    )
    .await;
    serde_json::from_slice(&bytes).unwrap()
}

pub(crate) fn put_source_facts_artifact(server: &Server, bytes: &[u8], kind: &str) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    let artifact = json!({
        "protocol_version":1,"artifact_id":"7","session_id":"11","navigation_id":"13",
        "frame_id":"17","parent_artifact_id":"0","creator_event_id":"19",
        "execution_context_id":"23","capture_origin":"dynamic_javascript",
        "kind":kind,"url":"https://example.test/source.js","mime_type":"text/javascript",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,
        "content_path":format!("blobs/{hash}.bin")
    });
    let mut artifact = artifact;
    if kind != "javascript" {
        artifact["capture_origin"] = json!("unknown");
    }
    server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    artifact
}

// This stand-in and invocation_site_worker take the request with cat, never
// the shell's read: read takes a pipe one byte per system call, which for a
// 4 MiB source request came close to the 5 s worker deadline and passed it on
// a loaded machine.
#[cfg(unix)]
pub(crate) fn source_facts_worker(directory: &Path, tail: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let worker = directory.join("source-facts-worker");
    std::fs::write(
        &worker,
        format!(
            "#!/bin/sh\nrequest=$(/bin/cat)\ncase \"$request\" in *'\"operation\":\"source_facts\"'*) ;; *) exit 2;; esac\n{tail}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700)).unwrap();
    worker
}
