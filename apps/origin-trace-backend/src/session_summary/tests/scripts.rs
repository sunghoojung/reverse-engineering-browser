//! Compiled script records and the join of their digests to stored text.
use super::*;
use crate::compiled_script::tests::{event, payload};

fn manifest_line(id: u64, kind: &str, digest: u8) -> String {
    let hash = hex::encode([digest; 32]);
    json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"9",
        "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
        "kind":kind,"url":"https://synthetic.invalid/source.js","mime_type":"text/javascript",
        "byte_size":40,"sha256":hash,"sensitive":kind == "response_body",
        "content_path":format!("blobs/{hash}.bin")})
    .to_string()
}

fn state(store: &Path) -> CaptureState<'_> {
    CaptureState {
        instance_id: "1:2",
        store,
        capture_mode: "stored",
        broker_connected: false,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    }
}

/// The digest every record below uses, by letter.
const A: u8 = 0xa1;
const B: u8 = 0xb2;
const C: u8 = 0xc3;
const D: u8 = 0xd4;
const E: u8 = 0xe5;

#[test]
fn script_text_is_joined_by_digest_and_missing_text_names_its_cause() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    // A: sent and stored. B: the network body is stored. C: a body claimed and
    // not stored. D: sent and never stored. E: not permitted. A again: a
    // syntax error over the same text, and a duplicate of D.
    let a = payload(A);
    let mut b = payload(B);
    b[5] = 3;
    let mut c = payload(C);
    c[5] = 3;
    let mut d = payload(D);
    d[7] = 2;
    d[80..88].fill(0);
    let mut e = payload(E);
    e[5] = 4;
    let mut failed = payload(A);
    failed[6] = 1;
    failed[7] = 2;
    failed[8..12].fill(0);
    failed[80..88].fill(0);
    let mut duplicate = d;
    duplicate[5] = 2;
    duplicate[8..12].copy_from_slice(&8u32.to_le_bytes());
    let lines = [a, b, c, d, e, failed, duplicate]
        .iter()
        .enumerate()
        .map(|(at, payload)| event(at as u64 + 1, payload).to_string())
        .collect::<Vec<_>>();
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    std::fs::write(
        artifacts.join("manifest.jsonl"),
        [
            manifest_line(1, "javascript", A),
            manifest_line(2, "response_body", B),
            // The same text, stored as a response body.
            manifest_line(3, "response_body", D),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    let scripts = &summary["script_sources"];
    assert_eq!(scripts["records"], "7");
    assert_eq!(scripts["by_outcome"]["compiled"], "6");
    assert_eq!(scripts["by_outcome"]["syntax_error"], "1");
    assert_eq!(scripts["by_origin"]["fetched"], "4");
    assert_eq!(scripts["by_origin"]["inline"], "3");
    assert_eq!(scripts["by_retention"]["queued"], "3");
    assert_eq!(scripts["by_retention"]["not_permitted"], "1");
    let join = &scripts["join"];
    // Four texts are claimed: A, B, C and D.
    assert_eq!(join["claimed"], "4");
    assert_eq!(join["checked"], "4");
    assert_eq!(join["stored_source"], "1");
    // D's queued text was never stored as a source, but a response body has
    // its digest, so the text is in the session and the join says where.
    assert_eq!(join["network_body"], "2");
    assert_eq!(join["queued_text_missing"], "0");
    assert_eq!(join["network_body_missing"], "1");
    let cause = |reason: &str| {
        scripts["causes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|cause| cause["reason"] == reason)
            .map(|cause| cause["count"].clone())
    };
    assert_eq!(cause("not_permitted"), Some(json!("1")));
    assert_eq!(cause("network_body_missing"), Some(json!("1")));
    assert_eq!(cause("queued_text_missing"), None);
    let checks = summary["checks"].as_array().unwrap();
    let missing = checks
        .iter()
        .filter(|check| check["code"] == "script_text_missing")
        .map(|check| check["reason"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(missing, ["not_permitted", "network_body_missing"]);
}

#[test]
fn a_queued_text_that_was_never_stored_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut queued = payload(D);
    queued[7] = 2;
    queued[80..88].fill(0);
    std::fs::write(&store, event(1, &queued).to_string() + "\n").unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    let join = &summary["script_sources"]["join"];
    assert_eq!(join["queued_text_missing"], "1");
    assert_eq!(join["stored_source"], "0");
    assert_eq!(join["manifest_complete"], true);
    let check = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "script_text_missing")
        .unwrap();
    assert_eq!(check["reason"], "queued_text_missing");
    assert_eq!(check["count"], "1");
}

/// `duplicate` claims the store holds the bytes, as `queued` does: a duplicate
/// of a text no stored source carries is as missing as a queued one.
#[test]
fn a_duplicate_of_a_text_never_stored_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut duplicate = payload(D);
    duplicate[5] = 2;
    duplicate[7] = 2;
    duplicate[80..88].fill(0);
    std::fs::write(&store, event(1, &duplicate).to_string() + "\n").unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    let join = &summary["script_sources"]["join"];
    assert_eq!(join["claimed"], "1");
    assert_eq!(join["queued_text_missing"], "1");
    assert_eq!(join["stored_source"], "0");
}

/// A text the renderer could not hold, was not permitted to keep, or dropped
/// for want of credit claims nothing, so nothing is missing for it.
#[test]
fn a_text_never_claimed_is_not_missing() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut lines = String::new();
    for (sequence, retention) in [(1u64, 4u8), (2, 7), (3, 8)] {
        let mut p = payload(D);
        p[5] = retention;
        p[7] = 2;
        p[80..88].fill(0);
        if retention == 7 {
            p[40..72].fill(0);
        }
        lines += &(event(sequence, &p).to_string() + "\n");
    }
    std::fs::write(&store, lines).unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    assert_eq!(summary["script_sources"]["records"], "3");
    let join = &summary["script_sources"]["join"];
    assert!(join.is_null() || join["claimed"] == "0");
    // Each is named for what it is, and none is a text a record said exists.
    let checks = summary["checks"].as_array().unwrap();
    let reasons: Vec<_> = checks
        .iter()
        .filter(|check| check["code"] == "script_text_missing")
        .map(|check| check["reason"].as_str().unwrap())
        .collect();
    assert!(!reasons.contains(&"queued_text_missing"));
    assert!(!reasons.contains(&"network_body_missing"));
}

#[test]
fn a_session_with_no_compiled_script_has_nothing_to_join() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    std::fs::write(&store, "").unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    assert_eq!(summary["script_sources"]["records"], "0");
    assert!(summary["script_sources"]["join"].is_null());
    assert!(
        !summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["code"] == "script_text_missing")
    );
}

/// Every reason the sources lane gives for a text or module that was not kept
/// is a failure the completeness verdict counts as a loss, and has a meaning
/// of its own: none is left to the unnamed ending or to a named exclusion.
#[test]
fn every_reason_a_source_was_not_kept_is_a_named_loss_in_the_verdict() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let reasons = [
        "compiled_script_source_backlog",
        "compiled_script_source_not_delivered",
        "complete_recording_credit_wait_expired",
        "wasm_bytes_too_large_to_copy",
        "wasm_error_text_backlog",
        "wasm_error_text_not_delivered",
        "wasm_module_backlog",
    ];
    let mut backlog = payload(A);
    backlog[7] = 8;
    backlog[80..88].fill(0);
    let mut lines = vec![event(1, &backlog).to_string()];
    lines.extend(reasons.iter().zip(2u64..).map(|(reason, sequence)| {
        super::event(sequence, "artifact", "artifact_capture_failed", 5, reason).to_string()
    }));
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let summary = summarize(&store, &artifacts, &state(&store));
    assert!(
        summary["completeness"]["losses"]
            .as_array()
            .unwrap()
            .contains(&json!("artifact_capture_failed")),
        "{}",
        summary["completeness"]
    );
    assert!(
        !summary["completeness"]["exclusions"]
            .as_array()
            .unwrap()
            .contains(&json!("buffers_left_out")),
        "{}",
        summary["completeness"]
    );
    for reason in reasons {
        let check = summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["reason"] == reason)
            .unwrap_or_else(|| panic!("{reason}: {}", summary["checks"]));
        assert_eq!(check["code"], "artifact_capture_failed");
        assert_eq!(check["severity"], "warning", "{check}");
        let message = check["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("({reason}): ")),
            "{reason} has no meaning: {message}"
        );
        assert!(message.contains("not stored"), "{message}");
    }
}
