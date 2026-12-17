//! The recording routes over HTTP: the contract answers for a session with a
//! recording and one without, a clear that removes the recording and the
//! index built from it, and evidence packages that never hold a recording.
use crate::support::evidence_packages::{EXPORT_PACKAGE_ROUTE, prepare_export_fixture};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stream that has its `stream_begin` and `stream_end` and nothing else, in
/// the one chunk the contract's container holds, with its manifest.
fn write_recording(server: &Server) {
    let header =
        |kind: u64, count: u64, payload: u64| 1u64 << 63 | kind << 56 | count << 48 | payload;
    let words = [
        header(0x01, 4, 1),
        1_000,
        0x000f_0007_0001_0002,
        0xabcd,
        3,
        header(0x08, 1, 2),
        5,
    ];
    let mut chunk = Vec::new();
    chunk.extend_from_slice(b"REBCHNK1");
    chunk.extend_from_slice(&1u32.to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes());
    chunk.extend_from_slice(&1u64.to_le_bytes());
    chunk.extend_from_slice(&0u64.to_le_bytes());
    chunk.extend_from_slice(&0u64.to_le_bytes());
    chunk.extend_from_slice(&(words.len() as u64).to_le_bytes());
    chunk.resize(64, 0);
    let body: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    chunk.extend_from_slice(&body);
    server.file("recording/streams/1/0.rebr", &chunk);
    let manifest = json!({
        "schema": "reb-recording-manifest-v1", "session_id": "42", "closed": true,
        "incomplete": [],
        "streams": [{
            "stream": 1, "process_id": 501, "thread_id": 7, "thread_kind": 1,
            "state": "ended", "words": words.len(), "discarded_words": 0,
            "chunks": [{"words": words.len(), "sha256": hex::encode(Sha256::digest(&body))}],
        }],
    });
    server.file("recording/manifest.json", manifest.to_string().as_bytes());
}

/// The listing, read again until the background worker has indexed the stream
/// far enough for a verdict: a request never waits for the index.
async fn whole_listing(server: &Server) -> Value {
    for _ in 0..400 {
        let response = server.get("/api/recording/streams").await;
        let bytes = assert_contract_response(response, "get", "/api/recording/streams", 200).await;
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        if answer["streams"][0]["verdict"]["verdict"] != "pending" {
            return answer;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the worker never finished indexing the stream");
}

#[tokio::test]
async fn a_session_without_a_recording_answers_by_contract() {
    let server = Server::start().await;
    let response = server.get("/api/recording/streams").await;
    let bytes = assert_contract_response(response, "get", "/api/recording/streams", 200).await;
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["recorded"], false);
    assert_eq!(answer["streams"], json!([]));
    for (path, route) in [
        (
            "/api/recording/functions?stream=1",
            "/api/recording/functions",
        ),
        ("/api/recording/steps?stream=1", "/api/recording/steps"),
        (
            "/api/recording/site?stream=1&kind=js&id=1&offset=0",
            "/api/recording/site",
        ),
        (
            "/api/recording/locate?stream=1&process_id=1&sequence=1",
            "/api/recording/locate",
        ),
    ] {
        let response = server.get(path).await;
        assert_contract_response(response, "get", route, 404).await;
    }
    let response = server.get("/api/recording/streams?stream=1").await;
    assert_contract_response(response, "get", "/api/recording/streams", 400).await;
}

#[tokio::test]
async fn a_whole_stream_is_listed_with_its_verdict_and_unknown_streams_are_not_found() {
    let server = Server::start().await;
    write_recording(&server);
    let answer = whole_listing(&server).await;
    assert_eq!(answer["recorded"], true);
    let stream = &answer["streams"][0];
    assert_eq!(stream["stream"], 1);
    assert_eq!(stream["state"], "ended");
    assert_eq!(stream["verdict"]["verdict"], "whole", "{stream:#}");
    assert_eq!(stream["verdict"]["coverage"]["javascript"], true);
    assert_eq!(stream["verdict"]["coverage"]["wasm"], true);
    // The control flow is whole; the outside inputs have a verdict of their
    // own, counted by reason, and so has the recording.
    let inputs = &stream["verdict"]["inputs"];
    assert_eq!(inputs["marked"], 0, "{inputs:#}");
    assert_eq!(inputs["marks_by_reason"]["too_many"], 0, "{inputs:#}");
    assert_eq!(answer["recording"]["inputs"]["streams"], 1);
    assert!(["held", "not_held"].contains(&inputs["state"].as_str().unwrap()));
    // A step page of a stream with no step is empty and at its end.
    let response = server
        .get("/api/recording/steps?stream=1&detail=instruction")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/recording/steps", 200).await;
    let page: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["at_end"], true);
    let response = server.get("/api/recording/steps?stream=9").await;
    assert_contract_response(response, "get", "/api/recording/steps", 404).await;
    let response = server.get("/api/recording/functions?stream=1").await;
    let bytes = assert_contract_response(response, "get", "/api/recording/functions", 200).await;
    let functions: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(functions["functions"], json!([]));
}

/// Clearing the capture removes the recording and the index built from it,
/// together with the events.
#[cfg(unix)]
#[tokio::test]
async fn capture_clear_removes_the_recording_and_its_index() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let socket = tempfile::tempdir().unwrap();
    let server = Server::start_with_args(&[
        "--broker-pid".into(),
        "2147483647".into(),
        "--socket".into(),
        socket.path().join("absent.sock").display().to_string(),
    ])
    .await;
    write_recording(&server);
    for name in ["events.jsonl", "trace.jsonl", "signals.jsonl"] {
        server.file(name, b"retained bytes\n");
        let guard = format!("{name}.reb-lock-v1");
        server.file(&guard, b"REB_EVIDENCE_GUARD_V1\n");
        fs::set_permissions(
            server.root.path().join(guard),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let listed = whole_listing(&server).await;
    assert_eq!(listed["streams"][0]["verdict"]["verdict"], "whole");
    let index = server.root.path().join("recording-index");
    assert!(index.is_dir(), "listing a stream builds its index folder");
    let cleared = server
        .action(
            "/api/capture/actions",
            json!({"action":"clear","confirm":true}),
        )
        .await;
    assert_eq!(cleared.status(), 200);
    assert!(!server.root.path().join("recording").exists());
    assert!(!index.exists());
    let listed: Value = server
        .get("/api/recording/streams")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        listed,
        json!({"schema":"recording-streams-v1","recorded":false,"streams":[]})
    );
    // Clearing again finds nothing to remove and still succeeds.
    let again = server
        .action(
            "/api/capture/actions",
            json!({"action":"clear","confirm":true}),
        )
        .await;
    assert_eq!(again.status(), 200);
}

/// An evidence package is made of events and artifacts the selection names;
/// a recording in the same session folder is not in it.
#[tokio::test]
async fn an_evidence_package_never_holds_the_recording() {
    let server = Server::start_with_helper_canaries(true).await;
    let selection = prepare_export_fixture(&server);
    write_recording(&server);
    let response = server.action(EXPORT_PACKAGE_ROUTE, selection).await;
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        package,
        serde_json::from_slice::<Value>(include_bytes!(
            "../../assets/evidence-packages/exported-v1.json"
        ))
        .unwrap(),
        "the package equals the one exported without a recording"
    );
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("REBCHNK1") && !text.contains("recording/"));
}
