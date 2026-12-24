//! Why each row's response body is or is not retained, and the snapshot a
//! repeated or late body record keeps.
use super::body_fixtures::{WITHOUT_RECORD, body, response_bodies, without_record};
use super::*;

#[test]
fn every_row_names_why_its_body_is_or_is_not_retained() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    response_bodies(&mut store);
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    catch_up(&mut index);
    let counts = index.response_bodies().unwrap();
    assert_eq!(counts["complete"], true);
    let cases = counts["cases"].as_object().unwrap();
    assert_eq!(
        cases
            .iter()
            .map(|(case, count)| format!("{case}={}", count.as_str().unwrap()))
            .collect::<Vec<_>>(),
        [
            "aborted=1",
            "cancelled=1",
            "cancelled_before_response=2",
            "captured=1",
            "captured_truncated=2",
            "empty=1",
            "failed_before_response=1",
            "malformed=1",
            "memory_cache=7",
            "no_response=1",
            "not_captured_session_budget=1",
            "not_modified=2",
            "partial=3",
            "pending=2",
            "redirected=1",
            "service_worker=1",
            "unobserved=2",
        ]
    );
    let document = page(&mut index, "limit=500");
    let rows = document["requests"].as_array().unwrap();
    let row = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
    // A refused end names the snapshot of the same response that is retained.
    let refused = &row("S1:R62:6")["response_body"];
    assert_eq!(refused["case"], "not_captured_session_budget");
    assert!(refused["artifact_id"].is_null());
    assert_eq!(refused["earlier_snapshot"]["artifact_id"], "89");
    assert_eq!(refused["earlier_snapshot"]["captured_length"], "45");
    assert_eq!(refused["earlier_snapshot"]["partial_index"], 2);
    assert!(row("S1:R62:1")["response_body"]["earlier_snapshot"].is_null());
    assert_eq!(
        row("S1:R62:12")["response_body"]["snapshots_withheld"],
        true
    );
    assert_eq!(
        row("S1:R62:1")["response_body"]["snapshots_withheld"],
        false
    );
    assert_eq!(counts["snapshots_withheld"], "1");
    // What arrived of a body whose end was not seen is named, and not as whole.
    let unseen = row("S1:R62:13");
    assert_eq!(unseen["response_body"]["case"], "unobserved");
    assert_eq!(unseen["response_body"]["artifact_id"], "90");
    assert_eq!(unseen["response_body"]["captured_length"], "10");
    assert_eq!(unseen["status"], 200);
    assert_eq!(
        (&unseen["time"], &unseen["duration_ns"]),
        (&json!("pending"), &Value::Null)
    );
    assert_eq!(row("S1:R62:14")["response_body"]["case"], "unobserved");
    assert_eq!(
        counts["earlier_snapshots"],
        json!({"not_captured_session_budget": "1"})
    );
    // A redirect then a failure, a cancel or no end is never redirected.
    for (id, case) in [
        ("S1:R62:9", "failed_before_response"),
        ("S1:R62:10", "cancelled_before_response"),
        ("S1:R62:11", "pending"),
        ("S1:R62:8", "not_modified"),
        ("S1:R61:25", "redirected"),
    ] {
        assert_eq!(row(id)["response_body"]["case"], case, "{id}");
    }
    // Each reuse source is the reuse's load only on its host and before it.
    for (id, found, reason, case) in [
        ("S1:R63:2", true, None, Some("captured_truncated")),
        ("S1:R63:4", true, None, Some("partial")),
        ("S1:R63:5", false, Some("not_recorded"), None),
        ("S1:R63:6", false, Some("host_differs"), None),
        ("S1:R63:7", false, Some("started_after"), None),
    ] {
        let source = &row(id)["memory_cache_source"];
        assert_eq!(source["found"], found, "{id}");
        assert_eq!(source["reason"].as_str(), reason, "{id}");
        assert_eq!(source["response_body"]["case"].as_str(), case, "{id}");
    }
    assert!(row("S1:R63:9")["memory_cache_source"].is_null());
    let reuse = rows.iter().find(|row| row["memory_cache"] == true).unwrap();
    let source = &reuse["memory_cache_source"];
    assert_eq!(source["id"], "S1:R61:20");
    assert_eq!(source["found"], true);
    // The ended body supersedes its snapshot, and names its own artifact.
    assert_eq!(source["response_body"]["artifact_id"], "78");
    assert_eq!(source["response_body"]["body_length"], "90");
    assert_eq!(source["response_body"]["response_started"]["process_id"], 7);
    let retained = rows.iter().find(|row| row["id"] == "S1:R61:20").unwrap();
    assert_eq!(retained["response_body"]["case"], "captured");
    assert!(retained["memory_cache_source"].is_null());
}

#[test]
fn a_script_is_a_source_artifact_whoever_asked_for_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    without_record(&mut store);
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let document = page(&mut index, "limit=100");
    let rows = document["requests"].as_array().unwrap();
    for (request, _, payload, case) in WITHOUT_RECORD {
        let id = format!("S1:R65:{request}");
        let row = rows.iter().find(|row| row["id"] == *id).unwrap();
        assert_eq!(row["response_body"]["case"], case, "{payload}");
    }
}

#[test]
fn a_repeated_or_late_body_record_keeps_the_retained_snapshot() {
    let context = json!({"tab_id": 3, "initiator_process_id": 64, "initiator_request_id": 1});
    // A duplicate line, then an older record read after the refusal.
    for late in [None, Some("3")] {
        let mut store = Store {
            events: Vec::new(),
            sequence: 0,
        };
        store.push(
            7,
            990,
            "request_started",
            b"GET late.example.test",
            context.clone(),
        );
        let response = store.push(
            7,
            990,
            "response_started",
            b"application/json",
            merge(context.clone(), json!({"status_code": 200})),
        );
        let child = |artifact: &str| {
            merge(
                context.clone(),
                json!({"parent_event_id": response, "artifact_id": artifact}),
            )
        };
        store.push(7, 990, "response_body", &body(3, 30, 30, 1), child("85"));
        store.push(7, 990, "response_body", &body(12, 60, 0, 0), child("0"));
        let mut repeated = store.events.last().unwrap().clone();
        if let Some(sequence) = late {
            repeated["sequence_number"] = json!(sequence);
        }
        store.events.push(repeated);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events.jsonl");
        write(&path, &store);
        let mut index = RequestIndex::new(&path);
        let document = page(&mut index, "limit=10");
        let body = &document["requests"][0]["response_body"];
        assert_eq!(body["case"], "not_captured_session_budget", "{late:?}");
        assert_eq!(body["earlier_snapshot"]["artifact_id"], "85", "{late:?}");
    }
}
