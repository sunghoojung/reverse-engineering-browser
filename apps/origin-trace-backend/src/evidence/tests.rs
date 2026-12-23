use super::identity::{DIGEST_READS, SETTLED};
use super::*;

#[test]
fn retained_bytes_that_changed_report_an_integrity_failure() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("blob.bin"), b"changed").unwrap();
    let artifact = json!({"content_path": "blob.bin", "byte_size": 7,
        "sha256": hex::encode(Sha256::digest(b"written"))});
    let error = verified_range(root.path(), &artifact, 0, 7).unwrap_err();
    assert_eq!(error.status, 500);
    assert_eq!(error.reason.code, Code::ArtifactIntegrity);
}

#[test]
fn request_body_artifact_is_sensitive_and_created_by_its_body_record() {
    let valid = json!({
        "protocol_version": 1,
        "artifact_id": "9",
        "session_id": "2",
        "navigation_id": "0",
        "frame_id": "3",
        "parent_artifact_id": "0",
        "creator_event_id": "14",
        "execution_context_id": "0",
        "capture_origin": "network_request",
        "kind": "request_body",
        "url": "https://api.example.test/getcaptcha/site?s=1",
        "mime_type": "application/json",
        "byte_size": 816,
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "sensitive": true,
        "content_path": "blobs/0000000000000000000000000000000000000000000000000000000000000000.bin"
    });
    assert!(validate_artifact(&mut valid.clone()).is_ok());
    for kind in [
        "request_body",
        "request_target",
        "request_headers",
        "response_headers",
        "cookie_list",
    ] {
        let mut base = valid.clone();
        base["kind"] = json!(kind);
        if kind == "request_target" {
            base["url"] = json!("https://api.example.test");
        }
        assert!(validate_artifact(&mut base.clone()).is_ok(), "{kind}");
        for (field, value) in [
            ("sensitive", json!(false)),
            ("capture_origin", json!("network_response")),
            ("execution_context_id", json!("4")),
            ("creator_event_id", json!("0")),
        ] {
            let mut artifact = base.clone();
            artifact[field] = value;
            assert!(validate_artifact(&mut artifact).is_err(), "{kind} {field}");
        }
    }
    let mut other = valid.clone();
    other["kind"] = json!("javascript");
    other["sensitive"] = json!(false);
    assert!(validate_artifact(&mut other).is_err());
    let mut legacy = valid;
    legacy.as_object_mut().unwrap().remove("capture_origin");
    legacy
        .as_object_mut()
        .unwrap()
        .remove("execution_context_id");
    assert!(validate_artifact(&mut legacy).is_err());
}

#[test]
fn runtime_typed_array_artifact_requires_bytecode_and_context() {
    let mut artifact = json!({
        "protocol_version": 1,
        "artifact_id": "1",
        "session_id": "2",
        "navigation_id": "0",
        "frame_id": "3",
        "parent_artifact_id": "0",
        "creator_event_id": "0",
        "execution_context_id": "4",
        "capture_origin": "runtime_typed_array",
        "kind": "bytecode_buffer",
        "url": "https://example.test/vm.js",
        "mime_type": "application/octet-stream",
        "byte_size": 32,
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "sensitive": false,
        "content_path": "blobs/0000000000000000000000000000000000000000000000000000000000000000.bin"
    });
    assert!(validate_artifact(&mut artifact).is_ok());

    artifact["kind"] = json!("javascript");
    assert!(validate_artifact(&mut artifact).is_err());
    artifact["kind"] = json!("bytecode_buffer");
    artifact["execution_context_id"] = json!("0");
    assert!(validate_artifact(&mut artifact).is_err());
}

#[test]
fn a_settled_store_digest_is_read_once_and_any_change_reads_it_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let reads = || {
        DIGEST_READS
            .lock()
            .unwrap()
            .iter()
            .filter(|read| **read == path)
            .count()
    };
    let identity = |path: &std::path::Path| {
        let mut read = 0;
        let identity = observed_identity(path, true, &mut |bytes| read += bytes);
        assert_eq!(read, path.metadata().unwrap().len(), "bytes accounted for");
        identity
    };
    // What a caller that may read at most 3 of the 4 bytes is told.
    let prompt = || observed_identity_within(&path, true, 3);
    std::fs::write(&path, b"one\n").unwrap();
    assert_eq!(prompt(), None);
    assert_eq!(reads(), 0);
    let first = identity(&path);
    assert_eq!(prompt(), None);
    // Read within SETTLED of the last change: a write in the same
    // change-time tick could follow, so the digest is read every time.
    assert_eq!(identity(&path), first);
    assert_eq!(reads(), 2);
    std::thread::sleep(SETTLED + std::time::Duration::from_millis(100));
    assert_eq!(identity(&path), first);
    assert_eq!(reads(), 3);
    // Settled: the same identity, size and times reuse it.
    assert_eq!(identity(&path), first);
    assert_eq!(prompt().as_ref(), Some(&first));
    assert_eq!(reads(), 3);
    // A same-size rewrite with the modification time restored.
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, b"two\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(prompt(), None);
    assert_ne!(identity(&path), first);
    assert_eq!(reads(), 4);
    assert_eq!(
        observed_identity_within(&path, true, 4),
        Some(identity(&path))
    );
}
