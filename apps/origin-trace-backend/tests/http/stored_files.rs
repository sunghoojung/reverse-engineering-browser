//! Files of a session that are gone or are not what was written, as a client
//! meets them: every answer that would have read them names the file, and none
//! says "nothing was there".
use crate::recording::{whole_listing, write_recording};
use crate::session_completeness::{Session, cause, codes, completeness, end, events_except};
use crate::support::{Server, assert_contract_response, jsonl, window_event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

async fn answer(server: &Server, path: &str, route: &str, status: u16) -> Value {
    let response = server.get(path).await;
    let bytes = assert_contract_response(response, "get", route, status).await;
    serde_json::from_slice(&bytes).unwrap()
}

async fn summary(server: &Server) -> Value {
    answer(server, "/api/session/summary", "/api/session/summary", 200).await
}

fn check<'a>(summary: &'a Value, code: &str) -> &'a Value {
    summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == code)
        .unwrap_or_else(|| panic!("{code} is no check of {:#}", summary["checks"]))
}

#[tokio::test]
async fn a_trace_or_signal_store_that_is_gone_is_named_by_every_answer_that_reads_it() {
    let server = Server::start().await;
    Session::honest()
        .with_broker(|broker| {
            broker["stores"]["origin_trace_lines"] = json!(1);
            broker["stores"]["request_signal_lines"] = json!(1);
        })
        .write(&server);
    server.file("trace.jsonl", b"{}\n");
    server.file("signals.jsonl", b"{}\n");
    assert_eq!(completeness(&server).await["verdict"], "complete");
    for name in ["trace.jsonl", "signals.jsonl"] {
        std::fs::remove_file(server.root.path().join(name)).unwrap();
    }
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(
        codes(&verdict),
        ["derived_store_missing", "derived_store_missing"]
    );
    let summary = summary(&server).await;
    let named = check(&summary, "derived_store_missing");
    assert_eq!(named["severity"], "warning");
    assert!(named["message"].as_str().unwrap().contains("trace.jsonl"));

    // A trace and a profile of a request that is there.
    let mut request = window_event(1, "network", "request_started", "");
    request["request_id"] = json!("5");
    server.file("events.jsonl", &jsonl(&[request]));
    let route = "/api/origin-trace";
    let query = "session_id=1&request_id=5&root_process_id=100&root_sequence_number=1";
    let trace = answer(&server, &format!("{route}?{query}"), route, 200).await;
    let gap = &trace["gaps"][0];
    assert_eq!(gap["reason"], "no_predecessor", "{trace:#}");
    let detail = gap["detail"].as_str().unwrap();
    assert!(
        detail.contains("(trace.jsonl) is not in this session"),
        "{detail}"
    );
    let route = "/api/request-signal-profile";
    let profile = answer(&server, &format!("{route}?{query}"), route, 500).await;
    let error = profile["error"].as_str().unwrap();
    assert!(
        error.contains("(signals.jsonl) is not in this session"),
        "{error}"
    );
}

#[tokio::test]
async fn an_event_store_that_is_gone_is_a_loss_and_never_an_invitation_to_open_a_page() {
    let server = Server::start().await;
    Session::honest().write(&server);
    assert_eq!(completeness(&server).await["verdict"], "complete");
    std::fs::remove_file(server.root.path().join("events.jsonl")).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "store_missing")["certainty"], "loss");
    let summary = summary(&server).await;
    assert_eq!(summary["completeness"]["verdict"], "incomplete");
    assert_eq!(check(&summary, "store_missing")["severity"], "error");
    let checks = summary["checks"].as_array().unwrap();
    assert!(checks.iter().all(|check| check["code"] != "no_events"));
}

/// A same-size change in the middle of the store, made while no backend ran
/// or while one does, is found although an index was built before it.
#[tokio::test]
async fn an_event_store_changed_in_place_is_read_again() {
    let server = Server::start().await;
    let mut events = events_except(1, 60, &[]);
    events.push(end(61, 100, 1, 1, 60, [0; 4]));
    Session::of(events).write(&server);
    let store = server.root.path().join("events.jsonl");
    // As a store that was closed some time ago.
    let closed = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let set = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&store)
            .unwrap()
    };
    set().set_modified(closed).unwrap();
    assert_eq!(completeness(&server).await["verdict"], "complete");
    let mut bytes = std::fs::read(&store).unwrap();
    assert!(bytes.len() > 9_000, "the change is far from both ends");
    let middle = bytes.len() / 2;
    let start = middle + bytes[middle..].iter().position(|b| *b == b'\n').unwrap() + 1;
    let end = start + bytes[start..].iter().position(|b| *b == b'\n').unwrap();
    bytes[start..end].fill(b'x');
    std::os::unix::fs::FileExt::write_all_at(&set(), &bytes, 0).unwrap();
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "malformed_records")["count"], "1");
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "1");
}

#[tokio::test]
async fn a_recording_file_that_is_gone_is_named_by_the_list_and_by_a_page_of_steps() {
    let server = Server::start().await;
    write_recording(&server);
    let whole = whole_listing(&server).await;
    assert_eq!(whole["recording"]["verdict"], "complete", "{whole:#}");
    let steps = "/api/recording/steps";
    let page = answer(&server, &format!("{steps}?stream=1"), steps, 200).await;
    assert_eq!(page["index"]["error"], Value::Null);
    std::fs::remove_file(server.root.path().join("recording/streams/1/0.rebr")).unwrap();
    let listing = whole_listing(&server).await;
    assert_eq!(listing["recording"]["verdict"], "not_complete");
    let failure = &listing["streams"][0]["verdict"]["first_failure"];
    assert_eq!(failure["condition"], 2, "{listing:#}");
    let page = answer(&server, &format!("{steps}?stream=1"), steps, 200).await;
    assert_eq!(page["index"]["error"]["reason"], "container", "{page:#}");
    // The whole folder, when the verifier's report says there was one.
    std::fs::remove_dir_all(server.root.path().join("recording")).unwrap();
    let route = "/api/recording/streams";
    assert_eq!(
        answer(&server, route, route, 200).await["recorded"],
        false,
        "nothing says there was a recording"
    );
    server.file(
        "recording-verification.json",
        json!({"schema": "reb-recording-verification-v1", "directory": "/session/recording",
            "browser_reasons": [], "manifest_readable": true, "closed": true, "session_id": "42",
            "words": 7, "incomplete": [], "unlisted_streams": [], "whole_streams": 0,
            "condition_5_checked": false, "complete": false, "streams": []})
        .to_string()
        .as_bytes(),
    );
    let listing = answer(&server, route, route, 200).await;
    assert_eq!(listing["recorded"], true, "{listing:#}");
    assert_eq!(listing["recording"]["verdict"], "not_complete");
    let refused = answer(&server, &format!("{steps}?stream=1"), steps, 422).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("recording-verification.json"),
        "{refused:#}"
    );
}

/// A transfer still open when the capture ended has a record that says only
/// that the receiver had not answered. The list of stored artifacts settles
/// it: a page with an open stream is not a damaged session.
#[tokio::test]
async fn a_response_open_at_the_end_is_lost_only_when_the_store_does_not_hold_it() {
    let body = b"data: tick 0\n\nda";
    let sha256 = hex::encode(Sha256::digest(body));
    let manifest = jsonl(&[
        json!({"protocol_version": 1, "session_id": "1", "artifact_id": "35",
        "navigation_id": "1", "creator_event_id": "4", "frame_id": "1", "parent_artifact_id": "0",
        "kind": "response_body", "sensitive": true, "byte_size": body.len(), "sha256": sha256,
        "content_path": format!("blobs/{sha256}.bin"), "url": "http://127.0.0.1/stream",
        "mime_type": "text/event-stream"}),
    ]);
    let ended = |sequence, artifact: &str| {
        let mut event = window_event(
            sequence,
            "artifact",
            "artifact_capture_failed",
            "capture_ended_before_acknowledgment",
        );
        event["artifact_id"] = json!(artifact);
        event
    };
    let session = |artifacts: &[&str]| {
        let last = 10 + artifacts.len() as u64;
        let mut events = events_except(1, 10, &[]);
        events.extend(
            (11..)
                .zip(artifacts)
                .map(|(sequence, id)| ended(sequence, id)),
        );
        events.push(end(last + 1, 100, 1, 1, last, [0; 4]));
        let mut session = Session::of(events);
        session.receiver["artifacts"] = json!({"accepted": 1, "manifest_bytes": manifest.len()});
        session
    };
    let server = Server::start().await;
    server.file(&format!("artifacts/blobs/{sha256}.bin"), body);
    server.file("artifacts/manifest.jsonl", &manifest);
    session(&["35"]).write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["receiver"]["artifact_ids"]["stored"], "1");
    let codes_of = |summary: &Value| summary["checks"].to_string();
    let checks = codes_of(&summary(&server).await);
    assert!(!checks.contains("artifact_capture_failed"), "{checks}");

    // One of two never reached the store: that one is lost, and only that one.
    let server = Server::start().await;
    server.file(&format!("artifacts/blobs/{sha256}.bin"), body);
    server.file("artifacts/manifest.jsonl", &manifest);
    session(&["35", "38"]).write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let lost = cause(&verdict, "artifact_capture_failed");
    assert_eq!(lost["count"], "1");
    let reason = "capture_ended_before_acknowledgment";
    assert_eq!(lost["reasons"][0]["reason"], reason);
    let answer = summary(&server).await;
    let named = check(&answer, "artifact_capture_failed");
    assert_eq!(
        (&named["count"], &named["reason"]),
        (&json!("1"), &json!(reason))
    );

    // A list that cannot be compared does not say which, so neither is claimed.
    let mut torn = manifest.clone();
    torn.extend_from_slice(b"{\"protocol_version\":9}\n");
    server.file("artifacts/manifest.jsonl", &torn);
    let verdict = completeness(&server).await;
    check(&summary(&server).await, "artifact_answers_missing");
    let open = cause(&verdict, "artifact_answers_missing");
    assert_eq!(
        (&open["certainty"], &open["count"]),
        (&json!("unproven"), &json!("2"))
    );
    assert!(
        !codes(&verdict).contains(&"artifact_capture_failed"),
        "{verdict:#}"
    );
}

/// A page that ends right after an eval takes the text along: the record of
/// the compile is stored, and no failure says that the text is not.
#[tokio::test]
async fn a_script_text_that_never_arrived_is_a_loss_of_the_session() {
    let text = b"window.answer = 40 + 2;\n";
    let sha256 = Sha256::digest(text);
    let mut record = [0u8; 128];
    record[0] = 3; // version
    record[2] = 128; // size
    record[4] = 1; // a classic script
    record[5] = 1; // its text was sent
    record[7] = 2; // written in the page
    record[8..12].copy_from_slice(&7u32.to_le_bytes()); // V8's script ID
    record[24..32].copy_from_slice(&99u64.to_le_bytes()); // execution context
    record[32..40].copy_from_slice(&(text.len() as u64).to_le_bytes());
    record[40..72].copy_from_slice(&sha256);
    let mut compiled = window_event(11, "artifact", "script_compiled", "");
    compiled["payload"] = json!(hex::encode(record));
    compiled["payload_size"] = json!(record.len());
    compiled["request_id"] = json!("0");
    let digest = hex::encode(sha256);
    let manifest = jsonl(&[
        json!({"protocol_version": 1, "session_id": "1", "artifact_id": "35",
        "navigation_id": "1", "creator_event_id": "11", "frame_id": "1", "parent_artifact_id": "0",
        "kind": "javascript", "sensitive": false, "byte_size": text.len(), "sha256": digest,
        "content_path": format!("blobs/{digest}.bin"), "url": "http://127.0.0.1/page",
        "mime_type": "text/javascript"}),
    ]);
    let session = |stored: usize, bytes: usize| {
        let mut events = events_except(1, 10, &[]);
        events.push(compiled.clone());
        events.push(end(12, 100, 1, 1, 11, [0; 4]));
        let mut session = Session::of(events);
        session.receiver["artifacts"] = json!({"accepted": stored, "manifest_bytes": bytes});
        session
    };
    let server = Server::start().await;
    session(0, 0).write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let lost = cause(&verdict, "script_text_missing");
    assert_eq!(
        (&lost["certainty"], &lost["count"]),
        (&json!("loss"), &json!("1"))
    );
    // The summary says the same, with the reason, and its verdict agrees.
    let answer = summary(&server).await;
    let named = check(&answer, "script_text_missing");
    assert_eq!(named["reason"], "queued_text_missing");
    assert_eq!(
        answer["completeness"]["losses"],
        json!(["script_text_missing"])
    );

    let server = Server::start().await;
    server.file(&format!("artifacts/blobs/{digest}.bin"), text);
    server.file("artifacts/manifest.jsonl", &manifest);
    session(1, manifest.len()).write(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
}

/// Chromium renumbers its cookie reasons and the like between versions, and
/// there is one list of their names. A session of a browser built on another
/// Chromium is read with it all the same, and the answers say so.
#[tokio::test]
async fn names_of_another_chromium_are_marked_where_they_are_read() {
    const CODE: &str = "chromium_names_of_another_version";
    let reads = [
        "/api/request-headers?session_id=1&request_id=3",
        "/api/request-cookies?session_id=1&request_id=3",
        "/api/cookie-provenance?session_id=1&name=sid",
    ];
    // The pinned Chromium is of the major version the list names.
    let names = include_str!("../../../research-ui/evidence_models_chromium.js");
    let (_, rest) = names.split_once("\"chromium\": \"").unwrap();
    let (major, _) = rest.split_once('.').unwrap();
    for (version, marked) in [
        (json!("151.1.95.0"), true),
        (json!(format!("{major}.1.99.57")), false),
        (Value::Null, false),
    ] {
        let server = Server::start().await;
        let mut session = Session::honest();
        session.configuration["browser_version"] = version.clone();
        session.write(&server);
        for read in reads {
            let route = read.split('?').next().unwrap();
            let note = &answer(&server, read, route, 200).await["chromium_names_note"];
            let said = note
                .as_str()
                .is_some_and(|note| note.contains("151.1.95.0"));
            assert_eq!(said, marked, "{read} for {version}: {note}");
        }
        let verdict = completeness(&server).await;
        assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
        let checks = summary(&server).await["checks"].to_string();
        assert_eq!(checks.contains(CODE), marked, "{checks}");
    }
}
