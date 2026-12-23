//! Evidence and artifact polling: byte windows, file changes, the capped
//! network window and public artifact fields.
use crate::support::{Server, assert_contract_response, jsonl, metadata_event, window_event};
use serde_json::{Value, json};

async fn assert_poll_response(server: &Server, path: &str, expected: Value) {
    let response = server.get(path).await;
    assert_eq!(response.status(), 200);
    let etag = response.headers()["etag"].clone();
    assert_eq!(
        response.bytes().await.unwrap().as_ref(),
        serde_json::to_vec(&expected).unwrap()
    );
    let unchanged = server
        .client
        .get(format!("{}{path}", server.url))
        .header("If-None-Match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    assert!(unchanged.bytes().await.unwrap().is_empty());
}

/// `older` is the byte offset of the oldest returned event when the window
/// left older events out: the `before` cursor that reads them.
fn event_response(events: &[Value], scan_end: usize, older: Option<usize>) -> Value {
    let limited = older.is_some();
    json!({
        "count": events.len(),
        "events": events,
        "network_events": events,
        "event_window": {"scope":"store", "scan_start":"0", "scan_end":scan_end.to_string(), "scan_limit":67108864, "events_limited":limited, "network_events_limited":limited, "malformed_lines":0,
            "next_before": older.map(|offset| offset.to_string())},
        "broker_connected": true,
        "capture_mode": "idle",
        "capture_state": "not_live",
        "capture_stopped": false,
        "capture_controls_available": false,
        "sequence_gaps": "0",
        "sequence_gaps_saturated": false,
        "queue_drops": "0",
        "queue_drops_saturated": false,
        "named_gaps": [],
        "broker_refusals": []
    })
}

#[tokio::test]
async fn evidence_polling_preserves_bytes_windows_and_file_changes() {
    let server = Server::start().await;
    assert_poll_response(&server, "/api/events", event_response(&[], 0, None)).await;
    let mut events: Vec<_> = (1..=5001).map(metadata_event).collect();
    server.file("events.jsonl", &jsonl(&events));
    assert_poll_response(
        &server,
        "/api/events?limit=2",
        event_response(
            &events[4999..],
            jsonl(&events).len(),
            Some(jsonl(&events[..4999]).len()),
        ),
    )
    .await;
    assert_poll_response(
        &server,
        "/api/events?limit=9999",
        event_response(
            &events[1..],
            jsonl(&events).len(),
            Some(jsonl(&events[..1]).len()),
        ),
    )
    .await;
    // Until the event index has read the whole store the tag can still move.
    server.wait_for_summary().await;
    let response = server.get("/api/events?limit=2").await;
    let previous_etag = response.headers()["etag"].clone();
    drop(response);
    // Once the event index has caught up, the window ends where it does, at
    // the last complete line: a final record without its newline is a record
    // still being written, as it is to the request list. The answer is then
    // the same bytes, and its tag, the digest of those bytes, is unchanged.
    events.push(metadata_event(5002));
    let append = |bytes: &[u8]| {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(server.root.path().join("events.jsonl"))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    append(&serde_json::to_vec(events.last().unwrap()).unwrap());
    let response = server
        .client
        .get(format!("{}/api/events?limit=2", server.url))
        .header("If-None-Match", previous_etag.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 304);
    assert_eq!(response.headers()["etag"], previous_etag);
    let response = server.get("/api/events?limit=2").await;
    assert_eq!(response.headers()["etag"], previous_etag);
    assert_eq!(
        response.bytes().await.unwrap().as_ref(),
        serde_json::to_vec(&event_response(
            &events[4999..5001],
            jsonl(&events[..5001]).len(),
            Some(jsonl(&events[..4999]).len())
        ))
        .unwrap()
    );
    // The newline completes the record, which changes the answer and its tag.
    append(b"\n");
    assert_poll_response(
        &server,
        "/api/events?limit=2",
        event_response(
            &events[5000..],
            jsonl(&events).len(),
            Some(jsonl(&events[..5000]).len()),
        ),
    )
    .await;
    server.file("rotated.jsonl", &jsonl(&[metadata_event(9000)]));
    std::fs::rename(
        server.root.path().join("rotated.jsonl"),
        server.root.path().join("events.jsonl"),
    )
    .unwrap();
    assert_poll_response(
        &server,
        "/api/events",
        event_response(
            &[metadata_event(9000)],
            jsonl(&[metadata_event(9000)]).len(),
            None,
        ),
    )
    .await;
    server.file("events.jsonl", b"");
    assert_poll_response(&server, "/api/events", event_response(&[], 0, None)).await;
    // One damaged line is skipped and counted, so it cannot fail every poll.
    let mut invalid = metadata_event(1);
    invalid["payload"] = json!("not-hex");
    for bad in [
        b"not-json\n".to_vec(),
        b"[]\n".to_vec(),
        vec![b'x'; 4097],
        jsonl(&[invalid]),
    ] {
        server.file("events.jsonl", &bad);
        let response = server.get("/api/events").await;
        assert_eq!(response.status(), 200);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["count"], 0);
        assert_eq!(body["event_window"]["malformed_lines"], 1);
    }
    server.file("events.jsonl", &jsonl(&[metadata_event(2)]));
    assert_poll_response(
        &server,
        "/api/events",
        event_response(
            &[metadata_event(2)],
            jsonl(&[metadata_event(2)]).len(),
            None,
        ),
    )
    .await;
    #[cfg(unix)]
    {
        std::fs::remove_file(server.root.path().join("events.jsonl")).unwrap();
        std::os::unix::fs::symlink(
            server.root.path().join("endpoint"),
            server.root.path().join("events.jsonl"),
        )
        .unwrap();
        assert_eq!(server.get("/api/events").await.status(), 500);
    }
}

#[tokio::test]
async fn capped_event_window_keeps_network_events_and_capture_totals() {
    let server = Server::start().await;
    let mut canvas_flood = Vec::new();
    for (sequence, kind) in [
        (1, "request_initiated"),
        (2, "request_started"),
        (3, "response_started"),
        (4, "request_completed"),
    ] {
        canvas_flood.push(window_event(sequence, "network", kind, "GET fixture.local"));
    }
    canvas_flood.push(window_event(285, "webgl", "gap", "280"));
    for sequence in 286..=5286 {
        canvas_flood.push(window_event(sequence, "canvas", "api_call", "fillRect"));
    }
    assert!(canvas_flood.len() > 5000);
    server.file("events.jsonl", &jsonl(&canvas_flood));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["count"], 5000);
    assert_eq!(body["sequence_gaps"], "280");
    assert_eq!(body["sequence_gaps_saturated"], false);
    assert_eq!(body["queue_drops"], "280");
    assert_eq!(body["queue_drops_saturated"], false);
    let events = body["events"].as_array().unwrap();
    assert_eq!(events.len(), 5000);
    assert_eq!(events[0]["sequence_number"], "287");
    assert_eq!(events.last().unwrap()["sequence_number"], "5286");
    assert!(events.iter().all(|event| event["category"] == "canvas"));
    let network = body["network_events"].as_array().unwrap();
    assert_eq!(network.len(), 4);
    assert_eq!(network[0]["type"], "request_initiated");
    assert_eq!(network[3]["type"], "request_completed");
    assert_eq!(body["event_window"]["scope"], "store");
    assert_eq!(body["event_window"]["events_limited"], true);
    assert_eq!(body["event_window"]["network_events_limited"], false);

    // A capped window full of non-canvas rows still drops the early gap record.
    // The capture-wide counters must not fall back to that truncated window.
    let mut webgl_flood = vec![
        window_event(1, "webgl", "api_call", "draw"),
        window_event(282, "webgl", "gap", "280"),
    ];
    for sequence in 283..=5282 {
        webgl_flood.push(window_event(sequence, "webgl", "api_call", "draw"));
    }
    server.file("events.jsonl", &jsonl(&webgl_flood));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["count"], 5000);
    assert_eq!(body["sequence_gaps"], "280");
    assert_eq!(body["queue_drops"], "280");
    let events = body["events"].as_array().unwrap();
    assert!(events.iter().all(|event| event["type"] != "gap"));
    assert!(events.iter().all(|event| event["sequence_number"] != "1"));
    assert_eq!(events[0]["sequence_number"], "283");
    assert_eq!(events.last().unwrap()["sequence_number"], "5282");
    assert_eq!(body["named_gaps"], json!([]));

    // Named vm reasons are bounded-capture limits from a live Wasm page. They
    // are listed beside queue_drops and are not in it, so a reader can tell
    // sampling budgets from queue loss in the same scope.
    let mut budgets = vec![
        window_event(1, "vm", "gap", "native_wasm_dispatch_budget_incomplete"),
        window_event(2, "vm", "gap", "native_wasm_indirect_budget_incomplete"),
    ];
    for sequence in 3..=5002 {
        budgets.push(window_event(sequence, "canvas", "api_call", "fillRect"));
    }
    server.file("events.jsonl", &jsonl(&budgets));
    let response = server.get("/api/events?limit=5000").await;
    let body: Value = serde_json::from_slice(
        &assert_contract_response(response, "get", "/api/events", 200).await,
    )
    .unwrap();
    assert_eq!(body["sequence_gaps"], "0");
    assert_eq!(body["queue_drops"], "0");
    assert!(
        body["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["type"] != "gap"),
        "both markers left the general window but stay in the scoped list"
    );
    assert_eq!(
        body["named_gaps"],
        json!([
            {"category":"vm","reason":"native_wasm_dispatch_budget_incomplete","count":"1"},
            {"category":"vm","reason":"native_wasm_indirect_budget_incomplete","count":"1"}
        ])
    );
}

#[tokio::test]
async fn artifact_polling_preserves_public_fields_and_validation() {
    let server = Server::start().await;
    // Records in [start, end) of a store `store_end` bytes long, read backward.
    let response = |artifacts: &[Value],
                    limit: usize,
                    start: usize,
                    end: usize,
                    store_end: usize| {
        json!({"count":artifacts.len(),"artifacts":artifacts,"artifact_receiver_configured":false,"artifact_receiver_connected":false,
            "query":{"direction":"backward","limit":limit,"returned":artifacts.len(),"store_end":store_end.to_string(),
                "next_after":end.to_string(),"next_before":(start > 0).then(|| start.to_string()),
                "limited":artifacts.len() == limit,"budget_exhausted":false,"filters":{},
                "scope":if start == 0 && end == store_end {"store"} else {"bounded_range"},
                "scan_start":start.to_string(),"scan_end":end.to_string(),"malformed_lines":0}})
    };
    assert_poll_response(&server, "/api/artifacts", response(&[], 500, 0, 0, 0)).await;
    let hash = "a".repeat(64);
    let records: Vec<_> = (1..=5001).map(|id| {
        let mut record = json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":format!("http://fixture.local/script-{id}.js"),"mime_type":"text/javascript","byte_size":1024,"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin"),"fixture_private_field":"must-not-be-disclosed"});
        if id % 2 == 0 {
            record["execution_context_id"] = json!("7");
            record["capture_origin"] = json!("dynamic_javascript");
        }
        record
    }).collect();
    let expected: Vec<_> = records
        .iter()
        .cloned()
        .map(|mut record| {
            let object = record.as_object_mut().unwrap();
            object.remove("content_path");
            object.remove("fixture_private_field");
            object.entry("execution_context_id").or_insert(json!("0"));
            object.entry("capture_origin").or_insert(json!("unknown"));
            record
        })
        .collect();
    server.file("artifacts/manifest.jsonl", &jsonl(&records));
    let offset = |count: usize| jsonl(&records[..count]).len();
    let end = offset(records.len());
    assert_poll_response(
        &server,
        "/api/artifacts?limit=2",
        response(&expected[4999..], 2, offset(4999), end, end),
    )
    .await;
    assert_poll_response(
        &server,
        "/api/artifacts?limit=9999",
        response(&expected[1..], 5000, offset(1), end, end),
    )
    .await;
    // The unfiltered read was a window: the newest 500 by default and 5,000
    // at most, with no cursor to the rest. Its next_before now pages the
    // whole manifest, oldest record included.
    let mut path = "/api/artifacts".to_owned();
    let mut pages = Vec::new();
    loop {
        let response = server.get(&path).await;
        let bytes = assert_contract_response(response, "get", "/api/artifacts", 200).await;
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        pages.push(page["artifacts"].as_array().unwrap().clone());
        match page["query"]["next_before"].as_str() {
            Some(before) => path = format!("/api/artifacts?before={before}"),
            None => break,
        }
    }
    assert_eq!(pages.len(), 11);
    assert!(pages[..10].iter().all(|page| page.len() == 500));
    assert_eq!(
        pages.into_iter().rev().flatten().collect::<Vec<_>>(),
        expected
    );
    // A line that is no record, or repeats an ID, is counted and hides
    // nothing else: of a repeated ID the newest read is listed.
    let mut sensitive = records[0].clone();
    sensitive["sensitive"] = json!(true);
    for bad in [
        jsonl(&records[1..2]),
        b"not-json\n".to_vec(),
        b"[]\n".to_vec(),
        jsonl(&[sensitive]),
        [vec![b'x'; 8193], b"\n".to_vec()].concat(),
        [vec![b'x'; 13 << 20], b"\n".to_vec()].concat(),
    ] {
        let store = [jsonl(&records[..1]), bad, jsonl(&records[1..3])].concat();
        server.file("artifacts/manifest.jsonl", &store);
        let response = server.get("/api/artifacts").await;
        let bytes = assert_contract_response(response, "get", "/api/artifacts", 200).await;
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(page["artifacts"], json!(expected[..3]));
        assert_eq!(page["query"]["malformed_lines"], 1);
        assert_eq!(page["query"]["scope"], "store");
    }
    // A last record without its newline is still being written and is left
    // for a later read, as every cursor read of the manifest leaves it.
    let mut pending = jsonl(&records[..1]);
    pending.extend_from_slice(&jsonl(&records[1..2])[..100]);
    server.file("artifacts/manifest.jsonl", &pending);
    let first = offset(1);
    assert_poll_response(
        &server,
        "/api/artifacts",
        response(&expected[..1], 500, 0, first, pending.len()),
    )
    .await;
    server.file("artifacts/manifest.jsonl", b"");
    assert_poll_response(&server, "/api/artifacts", response(&[], 500, 0, 0, 0)).await;
}
