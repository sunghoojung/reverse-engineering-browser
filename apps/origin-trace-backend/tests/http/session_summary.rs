//! The session summary: frame and gap counts, broker refusals and long
//! stores counted whole.
use crate::support::{Server, assert_contract_response, jsonl, metadata_event, window_event};
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn session_summary_counts_frames_and_explains_gaps() {
    let server = Server::start().await;
    let mut gap = window_event(4, "vm", "gap", "native_guest_sample_limit");
    gap["frame_id"] = json!("7");
    let mut events = vec![
        window_event(1, "wasm", "module_compiled", ""),
        window_event(2, "vm", "wasm_guest_dispatch", ""),
        gap,
    ];
    events[1]["frame_id"] = json!("7");
    server.file("events.jsonl", &jsonl(&events));
    server.wait_for_summary().await;
    let response = server.get("/api/session/summary").await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["events"]["total"], "3");
    assert_eq!(summary["events"]["frames"][0]["frame_id"], "7");
    assert_eq!(summary["events"]["frames"][0]["count"], "2");
    assert_eq!(summary["events"]["sequence_gaps"], "1");
    let codes = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["code"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        vec![
            "capture_not_live",
            "wasm_without_artifacts",
            "sequence_gaps",
            "named_gap"
        ]
    );
    assert_eq!(summary["checks"][3]["reason"], "native_guest_sample_limit");
    assert!(!String::from_utf8(bytes).unwrap().contains("fixture.local"));
    let unchanged = server
        .client
        .get(format!("{}/api/session/summary", server.url))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_contract_response(unchanged, "get", "/api/session/summary", 304).await;
    let bad = server.get("/api/session/summary?limit=1").await;
    assert_contract_response(bad, "get", "/api/session/summary", 400).await;
}

/// A broker_refusal as the broker stores it (protocol/broker-refusal-v1.md):
/// reason 5 (reserved) in the refused record's place, or reason 1 (protocol
/// version) on the broker's own stream.
fn refusal_event(sequence: u64, broker_stream: bool) -> Value {
    let mut payload = [0u8; 128];
    let mut put = |at: usize, size: usize, value: u64| {
        payload[at..at + size].copy_from_slice(&value.to_le_bytes()[..size]);
    };
    put(0, 2, 1);
    put(2, 2, 128);
    put(4, 2, if broker_stream { 1 } else { 5 });
    put(6, 2, if broker_stream { 2 } else { 1 });
    put(8, 2, if broker_stream { 2 } else { 3 });
    put(10, 2, 144);
    put(12, 2, 9);
    put(14, 2, 2);
    put(24, 8, 77);
    put(32, 8, sequence);
    put(40, 8, sequence * 1000);
    put(48, 4, 100);
    put(52, 4, 101);
    let mut event = metadata_event(sequence);
    for (key, value) in [
        ("type", json!("broker_refusal")),
        ("payload", json!(hex::encode(payload))),
        ("payload_size", json!(128)),
        ("tab_id", json!(0)),
        ("browser_context_id_high", json!("0")),
        ("browser_context_id_low", json!("0")),
        ("resource_type", json!(0)),
        ("request_id", json!("0")),
    ] {
        event[key] = value;
    }
    if broker_stream {
        event["process_id"] = json!(4294967295u64);
        event["thread_id"] = json!(0);
        event["sequence_number"] = json!("1");
        event["monotonic_time_ns"] = json!("77");
        event["navigation_id"] = json!("0");
        event["frame_id"] = json!("0");
    }
    event
}

// A record the broker refused leaves a broker_refusal in its place: the
// polling window, a filtered read and the summary count it by category and
// reason, decode it beside the payload, and its sequence is no gap.
#[tokio::test]
async fn broker_refusals_are_counted_decoded_and_fill_their_place() {
    let server = Server::start().await;
    let mut bad = refusal_event(3, false);
    bad["thread_id"] = json!(5);
    let events = [
        metadata_event(1),
        refusal_event(2, false),
        bad,
        metadata_event(4),
        refusal_event(9, true),
    ];
    server.file("events.jsonl", &jsonl(&events));
    let response = server.get("/api/events").await;
    let bytes = assert_contract_response(response, "get", "/api/events", 200).await;
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["broker_refusals"],
        json!([
            {"category": "network", "reason": "reserved", "count": "1"},
            {"category": "network", "reason": "protocol_version", "count": "1"}
        ])
    );
    assert_eq!(body["sequence_gaps"], "0");
    assert_eq!(body["queue_drops"], "0");
    assert_eq!(body["named_gaps"], json!([]));
    let decoded = &body["events"][1]["broker_refusal"];
    assert_eq!(decoded["status"], "decoded");
    assert_eq!(decoded["reason"], "reserved");
    assert_eq!(decoded["identity"], "refused");
    assert_eq!(decoded["refused"]["sequence_number"], "2");
    assert_eq!(decoded["refused"]["type"], 2);
    assert_eq!(
        body["events"][2]["broker_refusal"],
        json!({"status": "invalid"})
    );
    let broker = &body["events"][4]["broker_refusal"];
    assert_eq!(
        (&broker["identity"], &broker["reason"]),
        (&json!("broker"), &json!("protocol_version"))
    );
    assert_eq!(broker["refused"]["protocol_version"], 2);
    assert!(body["events"][0].get("broker_refusal").is_none());

    let filtered = server.get("/api/events?type=broker_refusal").await;
    let bytes = assert_contract_response(filtered, "get", "/api/events", 200).await;
    let filtered: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(filtered["count"], 3);
    // A filtered read tallies in its scan order, newest first.
    let mut pairs = filtered["broker_refusals"].as_array().unwrap().clone();
    pairs.reverse();
    assert_eq!(Value::Array(pairs), body["broker_refusals"]);
    assert_eq!(
        filtered["events"][0]["broker_refusal"]["reason"],
        "reserved"
    );

    server.wait_for_summary().await;
    let response = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        summary["events"]["broker_refusals"],
        body["broker_refusals"]
    );
    let refusals: Vec<_> = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["code"] == "broker_refusal")
        .collect();
    assert_eq!(refusals.len(), 2);
    assert_eq!(refusals[0]["severity"], "error");
    assert_eq!(refusals[0]["reason"], "reserved");
    assert_eq!(refusals[0]["count"], "1");
    assert_eq!(
        refusals[0]["message"],
        "The broker refused 1 network record at validation (reserved bytes that are not zero); only a broker_refusal record stands in for each."
    );
    assert!(
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|check| check["code"] != "sequence_gaps")
    );
}

// The summary counts the whole store from its indexes, says how far they
// have read while they catch up, and is tagged by its own bytes, so an answer
// read mid-store never revalidates as the complete one.
#[tokio::test]
async fn session_summary_counts_a_long_store_whole_and_is_tagged_by_its_bytes() {
    let server = Server::start().await;
    let summary = |tag: Option<String>| {
        let request = server
            .client
            .get(format!("{}/api/session/summary", server.url))
            // One answer reads up to 66 MiB of store in an unoptimized
            // build, several times the shared client's work.
            .timeout(Duration::from_secs(120));
        async move {
            let response = match tag {
                Some(tag) => request.header("If-None-Match", tag),
                None => request,
            }
            .send()
            .await
            .unwrap();
            let status = response.status().as_u16();
            let tag = response
                .headers()
                .get("etag")
                .map(|tag| tag.to_str().unwrap().to_owned());
            let bytes =
                assert_contract_response(response, "get", "/api/session/summary", status).await;
            let body = (status == 200).then(|| serde_json::from_slice::<Value>(&bytes).unwrap());
            (status, tag, body)
        }
    };
    // Every reader skips blank lines without parsing them, so blank lines
    // under the 4 KiB record limit stand in for a large store cheaply.
    const MIB: usize = 1024 * 1024;
    let blank = |mebibytes: usize, store: &mut Vec<u8>| {
        let mut line = vec![b' '; 4000];
        line.push(b'\n');
        for _ in 0..(mebibytes * MIB).div_ceil(line.len()) {
            store.extend_from_slice(&line);
        }
    };
    // The first record lies more than 64 MiB before the store's end, where
    // a summary of the newest bytes never looked.
    let mut store = Vec::with_capacity(66 * MIB);
    store.extend_from_slice(&jsonl(&[window_event(1, "wasm", "module_compiled", "")]));
    blank(65, &mut store);
    store.extend_from_slice(&jsonl(&[window_event(2, "canvas", "api_call", "")]));
    server.file("events.jsonl", &store);
    drop(store);
    // The indexes read a long store in steps; each answer says how far. The
    // bound counts answers, not time: every one folds more of the store, so
    // a slow machine needs no more of them, and 240 is many times the number
    // of 8 MiB steps in 66 MiB.
    let mut answers = Vec::new();
    let complete = loop {
        let (status, tag, body) = summary(None).await;
        assert_eq!(status, 200);
        let (tag, body) = (tag.expect("every answer is tagged"), body.unwrap());
        let done =
            body["events"]["scope"] == "store" && body["response_bodies"]["complete"] == true;
        answers.push((tag.clone(), body.clone()));
        if done {
            break (tag, body);
        }
        assert!(
            answers.len() < 240,
            "the summary never covered the whole store"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let (complete, body) = complete;
    assert_eq!(body["events"]["total"], "2");
    assert_eq!(body["events"]["scan_end"], body["events"]["store_end"]);
    assert!(
        body["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["code"] == "wasm_without_artifacts"),
        "{body}"
    );
    // An answer read mid-store never revalidates as the complete one.
    for (tag, partial) in &answers {
        if partial != &body {
            assert_ne!(tag, &complete);
            let (status, again, _) = summary(Some(tag.clone())).await;
            assert_eq!((status, again.as_ref()), (200, Some(&complete)));
        }
    }
    let (status, tag, _) = summary(Some(complete.clone())).await;
    assert_eq!((status, tag), (304, Some(complete)));
    // A first line longer than any record stops both indexes there: the
    // summary says what it cannot read rather than failing.
    let mut store = Vec::with_capacity(132 * MIB);
    store.resize(65 * MIB, b'x');
    store.push(b'\n');
    blank(65, &mut store);
    store.extend_from_slice(&jsonl(&[window_event(1, "wasm", "module_compiled", "")]));
    server.file("events.jsonl", &store);
    drop(store);
    server
        .wait_until("/api/session/summary", |summary| {
            summary["events"]["scope"] == "stopped"
        })
        .await;
    let (status, tag, body) = summary(None).await;
    let body = body.unwrap();
    assert_eq!(status, 200);
    assert!(tag.is_some());
    assert_eq!(body["events"]["scope"], "stopped");
    assert_eq!(body["events"]["total"], "0");
    let unreadable = body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "events_unreadable")
        .unwrap_or_else(|| panic!("{body}"));
    assert_eq!(unreadable["severity"], "error");
    let bodies = &body["response_bodies"];
    assert_eq!(bodies["available"], false);
    assert!(
        bodies["reason"].as_str().unwrap().contains("oversized"),
        "{bodies}"
    );
}

#[tokio::test]
async fn session_summary_counts_every_capture_refusal_by_reason() {
    let server = Server::start().await;
    let binary = |sequence, kind: &str, edit: &dyn Fn(&mut [u8; 128])| {
        let mut payload = [0u8; 128];
        payload[0] = 1;
        payload[2] = 128;
        edit(&mut payload);
        let mut event = window_event(sequence, "network", kind, "");
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(128);
        event
    };
    let events = vec![
        window_event(
            1,
            "artifact",
            "artifact_capture_failed",
            "active_memory_limit",
        ),
        window_event(
            2,
            "artifact",
            "artifact_capture_failed",
            "active_memory_limit",
        ),
        window_event(3, "artifact", "artifact_capture_failed", "body_too_large"),
        window_event(4, "artifact", "artifact_capture_failed", "Not A Reason"),
        binary(5, "request_body", &|p| p[5] = 10),
        binary(6, "request_body", &|p| p[5] = 4),
        binary(7, "request_target", &|p| {
            p[0] = 2;
            p[9] = 4;
        }),
        binary(8, "request_target", &|p| p[9] = 4),
        binary(9, "response_body", &|p| p[4] = 12),
        binary(10, "response_body", &|p| p[4] = 12),
        binary(11, "response_body", &|p| p[4] = 1),
    ];
    server.file("events.jsonl", &jsonl(&events));
    server.wait_for_summary().await;
    let response = server.get("/api/session/summary").await;
    let bytes = assert_contract_response(response, "get", "/api/session/summary", 200).await;
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    let found = |code: &str, reason: &str| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["code"] == code && check["reason"] == reason)
            .map(|check| check["count"].as_str().unwrap().to_owned())
    };
    assert_eq!(
        found("artifact_capture_failed", "active_memory_limit").as_deref(),
        Some("2")
    );
    assert_eq!(
        found("artifact_capture_failed", "body_too_large").as_deref(),
        Some("1")
    );
    assert_eq!(
        found("artifact_capture_failed", "unrecognized").as_deref(),
        Some("1")
    );
    assert_eq!(
        found(
            "request_content_not_retained",
            "not_captured_session_budget"
        )
        .as_deref(),
        Some("1")
    );
    // A version 1 target has no retention byte, so it is not counted.
    assert_eq!(
        found(
            "request_content_not_retained",
            "not_retained_session_budget"
        )
        .as_deref(),
        Some("1")
    );
    // Response body budget exhaustion is counted under its own category.
    let response = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["category"] == "response_body")
        .unwrap();
    assert_eq!(response["reason"], "not_captured_session_budget");
    assert_eq!(response["count"], "2");
    // An older browser's budget: named as such, with no control to raise.
    let message = response["message"].as_str().unwrap();
    assert!(
        message.contains("a limit of the browser that recorded this session"),
        "{message}"
    );
    assert!(
        !message.contains("REB_") && !message.contains("Raise"),
        "{message}"
    );
    assert!(response.get("budget_mib").is_none());
    assert_eq!(
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["code"] == "request_content_not_retained")
            .count(),
        3
    );
}
