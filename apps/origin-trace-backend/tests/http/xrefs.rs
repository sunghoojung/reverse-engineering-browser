//! Cross-references: an answer follows everything it was made from, not only
//! the event store.
use crate::support::vm::vm_artifact;
use crate::support::{Server, assert_contract_response, jsonl, metadata_event};
use serde_json::{Value, json};

async fn xrefs(server: &Server, selection: &str) -> Value {
    let bytes = assert_contract_response(
        server.get(&format!("/api/xrefs?{selection}")).await,
        "get",
        "/api/xrefs",
        200,
    )
    .await;
    serde_json::from_slice(&bytes).unwrap()
}

/// An owned module whose dispatch has 201 handlers, and its manifest row.
fn dispatcher(server: &Server) -> (Vec<u8>, Value) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../tools/fixtures/vm-dynamic-debug/wasm-ranked-dispatch.json"
    ))
    .unwrap();
    let bytes = hex::decode(fixture["module_hex"].as_str().unwrap()).unwrap();
    let mut artifact = vm_artifact(&server.root.path().join("artifacts"), &bytes, "3");
    artifact["kind"] = json!("wasm");
    artifact["mime_type"] = json!("application/wasm");
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(std::slice::from_ref(&artifact)),
    );
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    (bytes, artifact)
}

/// The answer given before a VM analysis is loaded was kept until the event
/// store grew, so a finished capture never showed the handler.
#[tokio::test]
async fn a_handler_asked_for_before_the_analysis_is_found_after_it() {
    let server = Server::start().await;
    let (_, artifact) = dispatcher(&server);
    // Where the handlers are is known from an analysis in another backend.
    let elsewhere = {
        let root = tempfile::tempdir().unwrap();
        Server::start_on(root, server.root.path(), &[]).await
    };
    let opcodes: Value = elsewhere
        .get("/api/analysis/vm/opcodes")
        .await
        .json()
        .await
        .unwrap();
    let source = &opcodes["workspaces"][0]["handlers"][0]["source"];
    let selection = format!(
        "kind=vm_handler&session_id=1&artifact_id=1&sha256={}&byte_offset={}&byte_size={}",
        artifact["sha256"].as_str().unwrap(),
        source["byte_offset"],
        source["byte_size"]
    );
    let before = xrefs(&server, &selection).await;
    assert_eq!(before["selection"]["reason"], "analysis-not-ready");
    assert_eq!(server.get("/api/analysis/vm/opcodes").await.status(), 200);
    // The next page of the list that was not ready is not held to it either.
    let next = format!(
        "{selection}&snapshot={}",
        before["snapshot"].as_str().unwrap()
    );
    for ask in [&next, &selection] {
        let after = xrefs(&server, ask).await;
        assert_eq!(after["selection"]["status"], "resolved", "{after}");
        assert_eq!(
            after["snapshot"], before["snapshot"],
            "the store is as it was"
        );
    }
}

/// An artifact's links come from the manifest, which a capture extends after
/// the events that name it.
#[tokio::test]
async fn an_artifact_and_its_children_are_found_as_the_manifest_grows() {
    let server = Server::start().await;
    let root = server.root.path().join("artifacts");
    let parent = vm_artifact(&root, b"parent()", "3");
    let child = |id: &str| {
        let mut child = parent.clone();
        child["artifact_id"] = json!(id);
        child["parent_artifact_id"] = json!("1");
        child
    };
    server.file("artifacts/manifest.jsonl", b"");
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    let selection = "kind=artifact&session_id=1&artifact_id=1";
    let missing = xrefs(&server, selection).await;
    assert_eq!(missing["selection"]["reason"], "not-retained");
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(&[parent.clone(), child("2")]),
    );
    let first = xrefs(&server, selection).await;
    assert_eq!(first["selection"]["status"], "resolved");
    assert_eq!(first["counts"]["out"]["total"], 1);
    server.file(
        "artifacts/manifest.jsonl",
        &jsonl(&[parent.clone(), child("2"), child("3")]),
    );
    // The pages of one list stay that list; a new one has the new child.
    let pinned = format!(
        "{selection}&snapshot={}",
        first["snapshot"].as_str().unwrap()
    );
    assert_eq!(xrefs(&server, &pinned).await, first);
    assert_eq!(xrefs(&server, selection).await["counts"]["out"]["total"], 2);
}

/// A module whose bytes were put back is read again, though neither the event
/// store nor the manifest says so.
#[tokio::test]
async fn module_bytes_that_were_restored_are_read() {
    let server = Server::start().await;
    let (bytes, artifact) = dispatcher(&server);
    let blob = format!("artifacts/{}", artifact["content_path"].as_str().unwrap());
    std::fs::remove_file(server.root.path().join(&blob)).unwrap();
    let selection = "kind=artifact&session_id=1&artifact_id=1";
    let without = xrefs(&server, selection).await.to_string();
    assert!(
        without.contains("module bytes are unavailable"),
        "{without}"
    );
    server.file(&blob, &bytes);
    let with = xrefs(&server, selection).await.to_string();
    assert!(!with.contains("module bytes are unavailable"), "{with}");
}
