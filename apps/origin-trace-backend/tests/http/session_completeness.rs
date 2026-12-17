//! get_session_completeness over stored sessions: the verdict comes from the
//! files on disk, and a session that cannot prove itself complete never reads
//! complete.
use crate::support::{Server, assert_contract_response, jsonl, window_event};
use serde_json::{Value, json};

/// A capture_stream_end record (protocol/capture-completeness-v1.md) as the
/// broker stores it.
fn stream_end(sequence: u64, process: u32, first: u64, last: u64, burned: u64) -> Value {
    let mut payload = [0u8; 64];
    payload[0..2].copy_from_slice(&1u16.to_le_bytes());
    payload[2..4].copy_from_slice(&64u16.to_le_bytes());
    payload[4..6].copy_from_slice(&1u16.to_le_bytes());
    payload[8..12].copy_from_slice(&process.to_le_bytes());
    payload[16..24].copy_from_slice(&first.to_le_bytes());
    payload[24..32].copy_from_slice(&last.to_le_bytes());
    payload[40..48].copy_from_slice(&burned.to_le_bytes());
    let mut event = window_event(sequence, "runtime", "capture_stream_end", "");
    event["payload"] = json!(hex::encode(payload));
    event["payload_size"] = json!(64);
    // The envelope carries nothing a stream end could use.
    event["resource_type"] = json!(0);
    event["request_id"] = json!("0");
    event
}

/// Stream 100 issued 1 to 10; number 3 was burned, and the end record is 11.
fn session(end: bool) -> Vec<u8> {
    let mut events: Vec<Value> = (1..=10)
        .filter(|sequence| *sequence != 3)
        .map(|sequence| window_event(sequence, "canvas", "api_call", ""))
        .collect();
    if end {
        events.push(stream_end(11, 100, 1, 10, 1));
    }
    jsonl(&events)
}

fn stop_record(bytes: u64, state: &str) -> Vec<u8> {
    let mut record = serde_json::to_vec(&json!({
        "schema": "reb-broker-stop-v1", "state": state, "clean": state == "stopped",
        "reason": "end_of_stream", "detail": "", "mode": "standard_input", "browser_connected": false,
        "drain": {"attempted": false, "completed": false, "records": 0},
        "stores": {"events_bytes": bytes, "events_lines": 10},
        "durability": {"synced": true, "full_sync": true},
        "counters": {"accepted": 10, "invalid": 0, "refusals_recorded": 0, "category_rejected": 0,
            "expired": 0, "sequence_gaps": 0, "queue_drops": 0, "stream_ends": 1}
    }))
    .unwrap();
    // A stop record is padded to a fixed size, which JSON allows.
    record.resize(4095, b' ');
    record.push(b'\n');
    record
}

fn receiver_record() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema": "reb-receiver-stop-v1", "state": "stopped", "clean": true, "reason": "end_of_input",
        "streams": {"opened": 0, "finished": 0, "aborted": 0, "abandoned": 0, "open_at_stop": 0,
            "dropped_after_refusal": 0},
        "artifacts": {"accepted": 0}, "refusals": {"invalid": 0, "sensitive_rejected": 0,
            "conflicts": 0, "io_errors": 0, "disk_reserve": 0},
        "recovery": {"removed_stream_files": 0, "recovered_manifest_bytes": 0},
        "durability": {"synced": true, "full_sync": true}
    }))
    .unwrap()
}

fn write_complete_session(server: &Server) {
    let events = session(true);
    server.file("events.jsonl", &events);
    server.file(
        "events.jsonl.broker-stop-v1.json",
        &stop_record(events.len() as u64, "stopped"),
    );
    server.file("artifacts/receiver-stop-v1.json", &receiver_record());
    server.file(
        "capture-configuration-v1.json",
        &serde_json::to_vec(&json!({"schema": "reb-capture-configuration-v1",
            "artifact_receiver": true, "category_mask": 4095, "category_mask_complete": true,
            "captures": {"request_content": true}}))
        .unwrap(),
    );
}

async fn completeness(server: &Server) -> Value {
    let response = server.get("/api/session/completeness").await;
    let bytes = assert_contract_response(response, "get", "/api/session/completeness", 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

fn codes(verdict: &Value) -> Vec<&str> {
    verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cause| cause["code"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_session_whose_records_agree_reads_complete_and_the_summary_says_so() {
    let server = Server::start().await;
    write_complete_session(&server);
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["capture"], "ended_clean");
    assert_eq!(verdict["streams"]["reported"], "1");
    // Nine events are stored of ten numbers issued; the tenth was burned.
    let stream = &verdict["streams"]["listed"][0];
    assert_eq!(
        (
            stream["issued"].as_str(),
            stream["stored"].as_str(),
            stream["missing"].as_str()
        ),
        (Some("10"), Some("9"), Some("0"))
    );
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["completeness"]["verdict"], "complete");
    assert_eq!(summary["completeness"]["read"], "get_session_completeness");
}

#[tokio::test]
async fn each_missing_record_makes_the_session_incomplete_with_a_named_cause() {
    let server = Server::start().await;
    write_complete_session(&server);
    for (name, code) in [
        ("events.jsonl.broker-stop-v1.json", "broker_stop_missing"),
        ("artifacts/receiver-stop-v1.json", "receiver_stop_missing"),
        ("capture-configuration-v1.json", "configuration_missing"),
    ] {
        let path = server.root.path().join(name);
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let verdict = completeness(&server).await;
        assert_eq!(verdict["verdict"], "incomplete", "{name}");
        assert!(codes(&verdict).contains(&code), "{name}: {verdict:#}");
        std::fs::write(path, kept).unwrap();
    }
    // A killed broker leaves the record it started with.
    let events = std::fs::read(server.root.path().join("events.jsonl")).unwrap();
    server.file(
        "events.jsonl.broker-stop-v1.json",
        &stop_record(events.len() as u64, "running"),
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(verdict["capture"], "ended_unclean");
    assert!(codes(&verdict).contains(&"broker_not_stopped"));
}

#[tokio::test]
async fn an_old_session_is_incomplete_not_an_error() {
    let server = Server::start().await;
    server.file("events.jsonl", &session(false));
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(verdict["capture"], "unknown");
    for code in [
        "broker_stop_missing",
        "receiver_stop_missing",
        "configuration_missing",
        "browser_end_missing",
    ] {
        assert!(codes(&verdict).contains(&code), "{code}: {verdict:#}");
    }
    // The hole number 3 left is not named a loss.
    assert_eq!(verdict["summary"]["losses"], "0");
    assert_eq!(verdict["streams"]["unreported"], "1");
    let summary = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(summary, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["completeness"]["verdict"], "incomplete");
    assert!(
        summary["completeness"]["unproven"]
            .as_array()
            .unwrap()
            .contains(&json!("browser_end_missing"))
    );
}

#[tokio::test]
async fn events_the_browser_issued_but_the_store_lacks_are_a_loss() {
    let server = Server::start().await;
    write_complete_session(&server);
    // The end record says the stream issued 1 to 14: four numbers are absent
    // beyond the burned one, at the end of the stream where a hole count
    // cannot see them.
    let mut events: Vec<Value> = (1..=10)
        .filter(|sequence| *sequence != 3)
        .map(|sequence| window_event(sequence, "canvas", "api_call", ""))
        .collect();
    events.push(stream_end(15, 100, 1, 14, 1));
    let bytes = jsonl(&events);
    server.file("events.jsonl", &bytes);
    server.file(
        "events.jsonl.broker-stop-v1.json",
        &stop_record(bytes.len() as u64, "stopped"),
    );
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    let cause = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == "stream_records_missing")
        .unwrap_or_else(|| panic!("{verdict:#}"));
    assert_eq!(cause["certainty"], "loss");
    assert_eq!(cause["count"], "4");
    assert_eq!(cause["streams"][0]["process_id"], 100);
}

#[tokio::test]
async fn a_session_with_no_event_store_names_that_and_the_route_takes_no_query() {
    let server = Server::start().await;
    let verdict = completeness(&server).await;
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(codes(&verdict), ["no_event_store"]);
    let bad = server.get("/api/session/completeness?limit=1").await;
    assert_contract_response(bad, "get", "/api/session/completeness", 400).await;
}
