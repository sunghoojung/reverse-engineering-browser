//! The code and the words of an answer that failed for a reason its caller can
//! put right: a file of the session that is gone, or one of the app's own that
//! cannot be used.
use crate::support::broker::{FakeBroker, capture_action};
use crate::support::source_facts::put_source_facts_artifact;
use crate::support::{Server, assert_contract_response, jsonl, metadata_event, window_event};
use serde_json::{Value, json};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Reads `path`, which must fail with 500 and `code`, and returns its words.
async fn failed(server: &Server, path: &str, route: &str, code: &str) -> String {
    let bytes = assert_contract_response(server.get(path).await, "get", route, 500).await;
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["code"], code, "{path}: {answer}");
    let error = answer["error"].as_str().unwrap();
    assert!(!error.contains("(os error"), "{path}: {error}");
    error.to_owned()
}

/// The artifact as every kind of read meets it.
const READS: [(&str, &str); 3] = [
    ("/api/artifacts/7/text", "/api/artifacts/{artifact_id}/text"),
    (
        "/api/artifacts/7/content",
        "/api/artifacts/{artifact_id}/content",
    ),
    ("/api/artifact-map?artifact_id=7", "/api/artifact-map"),
];

#[tokio::test]
async fn an_artifact_whose_file_is_gone_says_so_apart_from_one_that_changed() {
    let server = Server::start().await;
    let artifact = put_source_facts_artifact(&server, b"const value = 1;", "javascript");
    let path = artifact["content_path"].as_str().unwrap();
    let blob = server.root.path().join("artifacts").join(path);
    let aside = server.root.path().join("aside.bin");
    std::fs::rename(&blob, &aside).unwrap();
    for (path, route) in READS {
        let error = failed(&server, path, route, "evidence_unavailable").await;
        assert!(error.contains("is missing. Restore it"), "{error}");
    }
    symlink(&aside, &blob).unwrap();
    for (path, route) in READS {
        let error = failed(&server, path, route, "evidence_unavailable").await;
        assert!(error.contains("a link or a folder"), "{error}");
        assert!(error.contains("Restore the file"), "{error}");
    }
    std::fs::remove_file(&blob).unwrap();
    std::fs::rename(&aside, &blob).unwrap();
    mode(&blob, 0);
    for (path, route) in READS {
        let error = failed(&server, path, route, "evidence_unavailable").await;
        assert!(error.contains("Give your user read access"), "{error}");
    }
    mode(&blob, 0o600);
    for (path, _) in READS {
        assert_eq!(server.get(path).await.status(), 200, "{path}");
    }
    // Bytes that are there and are not the record's.
    for changed in [&b"const value = 2;"[..], b"const value"] {
        std::fs::write(&blob, changed).unwrap();
        for (path, route) in READS {
            failed(&server, path, route, "artifact_integrity").await;
        }
    }
}

#[tokio::test]
async fn a_store_that_cannot_be_read_says_what_to_give_back() {
    let server = Server::start().await;
    put_source_facts_artifact(&server, b"const value = 1;", "javascript");
    let mut request = window_event(1, "network", "request_started", "");
    request["request_id"] = json!("5");
    server.file("events.jsonl", &jsonl(&[request]));
    let route = "/api/request-signal-profile";
    let query = "session_id=1&request_id=5&root_process_id=100&root_sequence_number=1";
    let code = "evidence_unavailable";
    let error = failed(&server, &format!("{route}?{query}"), route, code).await;
    assert!(error.contains("restore it from there"), "{error}");

    let manifest = server.root.path().join("artifacts/manifest.jsonl");
    mode(&manifest, 0);
    for route in ["/api/session/context", "/api/session/summary"] {
        let error = failed(&server, route, route, code).await;
        assert!(error.contains("artifacts/manifest.jsonl cannot"), "{error}");
        assert!(error.contains("Give your user read access"), "{error}");
    }
    mode(&manifest, 0o600);
    let events = server.root.path().join("events.jsonl");
    mode(&events, 0);
    for route in ["/api/events", "/api/requests", "/api/backend-map"] {
        let error = failed(&server, route, route, code).await;
        assert!(error.contains("/events.jsonl cannot be read"), "{error}");
    }
}

#[tokio::test]
async fn a_saved_document_that_cannot_be_used_names_its_file() {
    let server = Server::start().await;
    let documents = [
        ("/api/api-collection", "collection.json"),
        ("/api/local-analyst", "analyst.json"),
    ];
    let code = "storage_failed";
    for (route, name) in documents {
        server.file(name, b"{broken");
        let path = server.root.path().join(name);
        let error = failed(&server, route, route, code).await;
        assert!(error.contains("store is malformed. "), "{error}");
        assert!(error.contains(&format!("/{name} is left as")), "{error}");
        mode(&path, 0);
        let error = failed(&server, route, route, code).await;
        assert!(error.contains("permission denied. "), "{error}");
        assert!(error.contains("give your user read access"), "{error}");
        mode(&path, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(server.get(route).await.status(), 200);
    }
}

async fn read_json(server: &Server, path: &str) -> Value {
    let response = server.get(path).await;
    assert_eq!(response.status(), 200, "{path}");
    response.json().await.unwrap()
}

#[tokio::test]
async fn a_folder_that_takes_no_file_is_named_and_the_evidence_stays() {
    let server = Server::start().await;
    let module = wat::parse_str("(module (func))").unwrap();
    let artifact = put_source_facts_artifact(&server, &module, "wasm");
    server.file("events.jsonl", b"");
    let folder = server.root.path().to_owned();
    let artifacts = folder.join("artifacts");
    let refused = async |path: &str, body: Value| {
        let response = server.action(path, body).await;
        let bytes = assert_contract_response(response, "post", path, 500).await;
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(answer["code"], "storage_failed", "{answer}");
        let error = answer["error"].as_str().unwrap();
        assert!(!error.contains("(os error"), "{error}");
        error.to_owned()
    };
    // The VM analysis of a session nobody can write is kept in memory.
    mode(&artifacts, 0o500);
    let analysis: Value = read_json(&server, "/api/analysis/vm").await;
    assert_eq!(analysis["summary"]["analyzed_artifacts"], 1);
    let workspace: Value = read_json(&server, "/api/analysis/vm/opcodes").await;
    assert_eq!(workspace["analysis_digest"], analysis["document_digest"]);
    let links: Value = read_json(&server, "/api/analysis/vm/host-links").await;
    assert_eq!(
        links["workspace_document_digest"],
        workspace["document_digest"]
    );
    assert!(!artifacts.join("analysis").exists());
    mode(&artifacts, 0o700);
    server.file("events.jsonl", &jsonl(&[metadata_event(2)]));
    assert_eq!(server.get("/api/analysis/vm").await.status(), 200);
    assert!(artifacts.join("analysis/vm-host-links-v1.json").is_file());
    // Its folder alone can be read-only too, over documents that are not.
    mode(&artifacts.join("analysis"), 0o500);
    server.file("events.jsonl", b"");
    let analysis: Value = read_json(&server, "/api/analysis/vm").await;
    let workspace: Value = read_json(&server, "/api/analysis/vm/opcodes").await;
    assert_eq!(workspace["analysis_digest"], analysis["document_digest"]);
    mode(&artifacts.join("analysis"), 0o700);
    // A derived document no file can replace does not take the analysis along.
    let derived = artifacts.join("analysis/vm-opcode-workspace-v2.json");
    std::fs::remove_file(&derived).unwrap();
    std::fs::create_dir_all(derived.join("kept")).unwrap();
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    assert_eq!(server.get("/api/analysis/vm").await.status(), 200);
    let route = "/api/analysis/vm/opcodes";
    let error = failed(&server, route, route, "storage_failed").await;
    assert!(error.contains("workspace is unavailable: "), "{error}");
    assert!(error.contains("Move it aside"), "{error}");

    let names = json!({"action":"set_wasm_annotations","sha256":artifact["sha256"],
        "entries":[{"function":0,"name":"start"}]});
    mode(&folder, 0o500);
    let error = refused("/api/wasm/annotations/actions", names.clone()).await;
    assert!(
        error.contains("could not be written: permission denied"),
        "{error}"
    );
    assert!(error.contains("Give your user write access"), "{error}");
    mode(&folder, 0o700);
    let saved = server.action("/api/wasm/annotations/actions", names).await;
    assert_eq!(saved.status(), 200);
    assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
}

/// A clear that cannot say it happened removes no events and no artifacts,
/// and says what it did remove.
#[tokio::test]
async fn a_clear_that_cannot_be_recorded_leaves_the_evidence() {
    let root = tempfile::tempdir().unwrap();
    let recording = root.path().join("recording");
    // A broker that was killed: its socket stays and its guard is free.
    let stale = root.path().join("broker.sock");
    drop(std::os::unix::net::UnixListener::bind(&stale).unwrap());
    let args = [
        "--socket".to_owned(),
        stale.display().to_string(),
        "--broker-pid".to_owned(),
        "2147483647".to_owned(),
        "--recording-directory".to_owned(),
        recording.display().to_string(),
        "--session-request-content".to_owned(),
        "--session-light-recording".to_owned(),
    ];
    let server = Server::start_in(root, &args).await;
    let unused = server.root.path().join("unused.sock");
    FakeBroker::start(server.root.path(), &unused).kill();
    put_source_facts_artifact(&server, b"const value = 1;", "javascript");
    server.file("events.jsonl", &jsonl(&[metadata_event(1)]));
    server.file("events.jsonl.cleared-v1.jsonl/kept", b"");
    std::fs::create_dir(&recording).unwrap();
    mode(&recording, 0o700);
    for removed in [true, false] {
        let clear = json!({"action":"clear","confirm":true});
        let answer = capture_action(&server, clear, 500).await;
        assert_eq!(answer["code"], "storage_failed", "{answer}");
        let error = answer["error"].as_str().unwrap();
        assert!(
            error.contains("so the events and artifacts stay."),
            "{error}"
        );
        assert!(error.contains("then clear again."), "{error}");
        let only = error.contains("Only the recording was cleared.");
        assert_eq!(only, removed, "{error}");
        assert!(!recording.exists());
        assert_eq!(server.get("/api/artifacts/7/content").await.status(), 200);
    }
    std::fs::remove_dir_all(server.root.path().join("events.jsonl.cleared-v1.jsonl")).unwrap();
    capture_action(&server, json!({"action":"clear","confirm":true}), 200).await;
}
