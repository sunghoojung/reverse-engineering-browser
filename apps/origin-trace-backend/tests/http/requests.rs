//! Request reads: signal profiles, the request stack contract, request
//! detail routes, HAR export and the request index of a large session.
use crate::support::{
    Server, assert_contract_response, assert_schema, jsonl, metadata_event, specification,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// A profile is found by its exact root however many newer profiles follow
/// it, a later record for the same root replaces it, and a damaged line stops
/// every lookup rather than answering from the records around it.
#[tokio::test]
async fn signal_profiles_are_found_at_any_age_by_their_root() {
    let server = Server::start().await;
    let profile = |request: u64, sequence: u64, count: &str| {
        json!({"protocol_version":1,"document_kind":"request-signal-profile","session_id":"1",
            "request_id":request.to_string(),"root_event":{"process_id":7,"sequence_number":sequence.to_string()},
            "initiator_event":null,"navigation_id":"1","frame_id":"1",
            "signals":[{"category":"canvas","relation":"same_context","confidence":"correlated",
                "event_count":count,"first_event":{"process_id":7,"sequence_number":"1"},
                "last_event":{"process_id":7,"sequence_number":"1"}}],
            "coverage":{"parent_depth":0,"parent_depth_limit":32,"copied_from_initiator":false,
                "retention_truncated":false,"parent_depth_limited":false,"count_saturated":false}})
        .to_string()
    };
    let path = server.root.path().join("signals.jsonl");
    let mut lines = vec![profile(1, 2, "3")];
    lines.extend((2..12_002).map(|request| profile(request, request * 2, "1")));
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let route = |request: u64, sequence: u64| {
        format!(
            "/api/request-signal-profile?session_id=1&request_id={request}&root_process_id=7&root_sequence_number={sequence}"
        )
    };
    // 503 while the store of profiles is first indexed.
    server
        .wait_until(&route(1, 2), |profile| profile["request_id"] == "1")
        .await;
    let response = server.get(&route(1, 2)).await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body["request_id"], "1",
        "the oldest of 12,001 profiles is found"
    );
    assert_eq!(body["signals"][0]["event_count"], "3");
    assert_eq!(
        server.get(&route(1, 3)).await.status(),
        404,
        "only the exact root selects it"
    );

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(&mut file, (profile(1, 2, "9") + "\n").as_bytes()).unwrap();
    let body: Value = server.get(&route(1, 2)).await.json().await.unwrap();
    assert_eq!(
        body["signals"][0]["event_count"], "9",
        "a later record replaces it"
    );

    // A line that is no profile hides only itself. A profile that is not
    // found may have been in it, so that answer names its bytes.
    let start = path.metadata().unwrap().len();
    std::io::Write::write_all(&mut file, b"{\"truncated\":\n").unwrap();
    let response = server.get(&route(1, 2)).await;
    assert_eq!(response.status(), 200);
    let response = server.get(&route(1, 3)).await;
    assert_eq!(response.status(), 404);
    let body: Value = response.json().await.unwrap();
    let named = format!("bytes {start} to {} (not a valid record)", start + 14);
    assert!(body["error"].as_str().unwrap().contains(&named), "{body}");
}

/// Twenty thousand requests outnumber the 5,000-event network window four to
/// one. The request index still counts, filters, pages and locates each one,
/// and get_events reads any row's records from its first offset.
/// Capture keeps up to 256 frames per task segment; the contract must allow it.
#[test]
fn request_stack_contract_admits_a_full_256_frame_task_segment() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let frame = json!({"index": 0, "kind": "javascript", "async": false, "script_id": 1, "position": 1,
        "resolution": {"status": "unresolved", "reason": "script_identity_missing"}});
    let stack = |frames: usize, recorded: usize| {
        json!({"status": "recorded", "request": {"process_id": 1, "request_id": "2"},
            "task_segments": [{"index": 0, "kind": "set_timeout", "state": "captured",
                "recorded": recorded, "bounded": true, "digest": null,
                "frames_retained": true, "frames": vec![frame.clone(); frames]}]})
    };
    let schema = json!({"$ref": "#/components/schemas/RequestStack"});
    assert_schema(&spec, &schema, &stack(256, 256), "256-frame segment");
    let validator = jsonschema::validator_for(&json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/checked",
        "checked": schema,
        "components": spec["components"],
    }))
    .unwrap();
    assert!(
        !validator.is_valid(&stack(257, 256)),
        "257 frames stays out of contract"
    );
    assert!(
        !validator.is_valid(&stack(256, 257)),
        "257 recorded stays out of contract"
    );
}

#[tokio::test]
async fn request_detail_routes_report_what_their_read_covered() {
    let server = Server::start().await;
    let spec = specification();
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    let mut headers = vec![0u8; 128];
    headers[0] = 1;
    headers[2] = 128;
    headers[4] = 2;
    headers[5] = 3;
    headers[48] = 1;
    let events = vec![
        event(1, 17, "request_started", 0, b""),
        event(2, 17, "request_headers", 1, &headers),
        event(3, 18, "request_started", 0, b""),
    ];
    let mut store = jsonl(&events);
    store.extend_from_slice(b"{\"protocol_version\":3,\"session\n");
    server.file("events.jsonl", &store);
    let read = async |path: &str, schema: &str| {
        let document: Value = server.get(path).await.json().await.unwrap();
        assert_schema(
            &spec,
            &json!({"$ref": format!("#/components/schemas/{schema}")}),
            &document,
            path,
        );
        document
    };

    // A read folds the request index for a bounded slice first. On a loaded
    // machine opening the index can spend that slice, and until the index
    // places this request the read scans the whole small store and says so.
    let mut answers = 0;
    let indexed = loop {
        let indexed = read(
            "/api/request-headers?session_id=1&request_id=17",
            "RequestHeaders",
        )
        .await;
        if indexed["coverage"]["scope"] == "request_range" {
            break indexed;
        }
        assert_eq!(indexed["coverage"]["scope"], "store", "{indexed}");
        assert_eq!(indexed["coverage"]["complete"], true, "{indexed}");
        assert_eq!(indexed["coverage"]["malformed_lines"], 1, "{indexed}");
        answers += 1;
        assert!(
            answers < 240,
            "the request index never placed request 17: {indexed}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(indexed["coverage"]["complete"], true);
    assert_eq!(indexed["hops"][0]["request"][0]["state"], "empty");
    // A damaged line past the request's bytes is outside this read.
    assert_eq!(indexed["coverage"]["malformed_lines"], 0);

    // A filtered read keeps going past the damaged line and says it did, so
    // Traffic and the agent recipe still read this request's records.
    let filtered = read(
        "/api/events?session_id=1&request_id=17&category=network",
        "Events",
    )
    .await;
    assert_eq!(filtered["count"], 2, "{filtered}");
    assert_eq!(filtered["query"]["malformed_lines"], 1, "{filtered}");

    // No row names this request, and the whole small store was read.
    let unknown = read(
        "/api/request-cookies?session_id=1&request_id=99",
        "RequestCookies",
    )
    .await;
    assert_eq!(unknown["coverage"]["scope"], "store", "{unknown}");
    assert_eq!(unknown["coverage"]["complete"], true);
    assert_eq!(unknown["coverage"]["malformed_lines"], 1);

    let provenance = read(
        "/api/cookie-provenance?session_id=1&name=sid",
        "CookieProvenance",
    )
    .await;
    assert_eq!(provenance["coverage"]["scope"], "store", "{provenance}");

    let stack = read(
        "/api/request-stack?process_id=7&request_id=17",
        "RequestStack",
    )
    .await;
    assert_eq!(stack["status"], "not_recorded", "{stack}");
    assert_eq!(stack["coverage"]["scope"], "request_range");
}

/// The HAR export writes every hop of every selected row: a redirect keeps
/// its own entry pointing at the next hop, a failed request keeps an entry
/// with status 0, and header values come from the hop's verified block, with
/// credential values only when asked for.
#[tokio::test]
async fn request_har_exports_redirect_and_failed_hops_with_their_headers() {
    let server = Server::start().await;
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    // A version 2 request_target: https, no port, the path and query whole.
    let target = |text: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[8]) = (2, 128, 2);
        out[4..8].copy_from_slice(&(text.len() as u32).to_le_bytes());
        out[12..12 + text.len()].copy_from_slice(text);
        out
    };
    let block = b"Accept: */*\r\nAuthorization: Bearer har-SECRET\r\n";
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5]) = (1, 128, 2, 1);
    headers[8..12].copy_from_slice(&2u32.to_le_bytes());
    headers[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let mut sent = event(3, 17, "request_headers", 1, &headers);
    sent["artifact_id"] = json!("5");
    let mut redirected = event(4, 17, "request_redirected", 1, b"GET example.test");
    redirected["status_code"] = json!(302);
    let mut response = event(6, 17, "response_started", 4, b"GET example.test");
    response["status_code"] = json!(200);
    let mut failed = event(9, 18, "request_failed", 8, b"");
    failed["error_code"] = json!(-105);
    let events = vec![
        event(1, 17, "request_started", 0, b"GET example.test"),
        event(2, 17, "request_target", 1, &target(b"/start?x=1")),
        sent,
        redirected,
        event(5, 17, "request_target", 4, &target(b"/next")),
        response,
        event(7, 17, "request_completed", 6, b""),
        event(8, 18, "request_started", 0, b"POST unreachable.test"),
        failed,
    ];
    server.file("events.jsonl", &jsonl(&events));
    let hash = hex::encode(Sha256::digest(block));
    let artifact = json!({"protocol_version":1,"artifact_id":"5","session_id":"1","navigation_id":"0",
        "frame_id":"9","parent_artifact_id":"0","creator_event_id":"3","execution_context_id":"0",
        "capture_origin":"network_request","kind":"request_headers","url":"https://example.test/start",
        "mime_type":"text/plain","byte_size":block.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")});
    server.file(&format!("artifacts/blobs/{hash}.bin"), block);
    server.file(
        "artifacts/manifest.jsonl",
        format!("{artifact}\n").as_bytes(),
    );
    let route = "/api/requests/har";
    let read = async |query: &str| -> Value {
        let response = server.get(&format!("{route}?{query}")).await;
        assert_eq!(
            response.headers()["content-disposition"],
            "attachment; filename=\"origin-trace.har\""
        );
        let bytes = assert_contract_response(response, "get", route, 200).await;
        serde_json::from_slice(&bytes).unwrap()
    };
    // An export holds the rows the request index has folded.
    server.wait_for_index().await;
    let har = read("").await;
    assert_eq!(har["log"]["_reb"]["index"]["complete"], true);
    let log = &har["log"];
    assert_eq!(log["version"], "1.2");
    assert_eq!(log["_reb"]["error"], Value::Null, "{log}");
    assert_eq!(log["_reb"]["rows"], 2);
    assert_eq!(log["_reb"]["entries"], 3);
    assert_eq!(
        log["_reb"]["outcomes"],
        json!({"redirect": 1, "complete": 1, "failed": 1})
    );
    let entries = log["entries"].as_array().unwrap();
    let (first, second, third) = (&entries[0], &entries[1], &entries[2]);
    assert_eq!(first["request"]["url"], "https://example.test/start?x=1");
    assert_eq!(
        first["request"]["queryString"],
        json!([{"name": "x", "value": "1"}])
    );
    assert_eq!(first["response"]["status"], 302);
    assert_eq!(
        first["response"]["redirectURL"],
        "https://example.test/next"
    );
    assert_eq!(first["_reb"]["outcome"], "redirect");
    assert_eq!(first["_reb"]["request_id"], "17");
    assert_eq!(first["_reb"]["url_complete"], true);
    assert_eq!(first["startedDateTime"], "1970-01-01T00:00:00.001Z");
    assert_eq!(first["time"], 3.0);
    assert_eq!(
        first["request"]["headers"],
        json!([{"name": "Accept", "value": "*/*"},
            {"name": "Authorization", "value": "", "_reb_withheld": true, "_reb_value_bytes": 17}])
    );
    assert_eq!(first["_reb"]["request_headers"]["source"], "network");
    assert_eq!(second["request"]["url"], "https://example.test/next");
    assert_eq!(second["response"]["status"], 200);
    assert_eq!(second["_reb"]["outcome"], "complete");
    assert_eq!(second["_reb"]["hop"], 1);
    assert_eq!(third["request"]["method"], "POST");
    assert_eq!(third["response"]["status"], 0);
    assert_eq!(third["_reb"]["outcome"], "failed");
    assert_eq!(third["_reb"]["error_code"], -105);
    assert_eq!(third["_reb"]["url_complete"], false);
    assert!(!har.to_string().contains("har-SECRET"));
    // Asked for, the same entry carries the captured credential value.
    let returned = read("credential_values=1").await;
    assert_eq!(
        returned["log"]["entries"][0]["request"]["headers"][1],
        json!({"name": "Authorization", "value": "Bearer har-SECRET"})
    );
    assert_eq!(returned["log"]["_reb"]["credential_values"], "returned");
    // The list's filters select the rows; a page is never one.
    let failed_only = read("failed=1").await;
    assert_eq!(failed_only["log"]["_reb"]["rows"], 1);
    assert_eq!(
        failed_only["log"]["entries"][0]["_reb"]["outcome"],
        "failed"
    );
    // Pages of rows hold the same entries, each row with every hop, and say
    // the total and where the next one starts.
    let mut paged = Vec::new();
    for (offset, next) in [(0, json!(1)), (1, json!(null))] {
        let page = read(&format!("offset={offset}&limit=1")).await;
        let marks = &page["log"]["_reb"];
        assert_eq!(marks["rows"], 1);
        assert_eq!(
            marks["page"],
            json!({"offset": offset, "limit": 1, "totals": {"rows": 2}, "next_offset": next})
        );
        paged.extend(page["log"]["entries"].as_array().unwrap().clone());
    }
    assert_eq!(&paged, entries);
    assert!(log["_reb"].get("page").is_none());
    // Traffic's selection: the exact rows, in the order named.
    let ids = [&third, &first].map(|entry| entry["_reb"]["row_id"].as_str().unwrap().to_owned());
    let selected = read(&format!("rows={}", ids.join(","))).await;
    let selected = selected["log"]["entries"].as_array().unwrap();
    assert_eq!(selected.len(), 3);
    assert_eq!(selected[0]["_reb"]["outcome"], "failed");
    assert_eq!(selected[1]["_reb"]["hop"], 0);
    for (query, status) in [
        ("limit=0", 400),
        ("since=1", 400),
        ("rows=nope", 404),
        ("rows=a&failed=1", 400),
    ] {
        assert_contract_response(
            server.get(&format!("{route}?{query}")).await,
            "get",
            route,
            status,
        )
        .await;
    }
}

#[tokio::test]
async fn request_index_reaches_every_request_of_a_large_session() {
    let server = Server::start().await;
    let mut lines = String::new();
    let mut sequence = 0u64;
    let mut push = |request: u64, kind: &str, payload: &str, extra: Value| {
        sequence += 1;
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":"0","request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1 + request % 4,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":11,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false});
        for (key, value) in extra.as_object().unwrap() {
            event[key] = value.clone();
        }
        lines.push_str(&event.to_string());
        lines.push('\n');
    };
    for request in 1..=20_000u64 {
        push(
            request,
            "request_started",
            &format!("GET host{}.example.test", request % 10),
            json!({}),
        );
        push(
            request,
            "request_completed",
            "completed",
            json!({"status_code": if request % 100 == 0 { 500 } else { 200 }}),
        );
    }
    server.file("events.jsonl", lines.as_bytes());
    let window: Value = server
        .get("/api/events?limit=5000")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        window["network_events"].as_array().unwrap().len(),
        5000,
        "the polling window still holds 2,500 requests"
    );
    server.wait_for_index().await;
    let first = server.get("/api/requests?limit=500").await;
    let etag = first.headers().get("etag").unwrap().clone();
    let first: Value = first.json().await.unwrap();
    assert_eq!(
        (first["total"].as_u64(), first["matching"].as_u64()),
        (Some(20_000), Some(20_000))
    );
    assert_eq!(first["index"]["complete"], true);
    assert_eq!(first["facets"]["tabs"].as_array().unwrap().len(), 4);
    assert!(
        server
            .root
            .path()
            .join("events.jsonl.requests-v2")
            .is_file(),
        "the index is kept beside the store"
    );
    let unchanged = server
        .client
        .get(format!("{}/api/requests?limit=500", server.url))
        .header("if-none-match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    let last: Value = server
        .get("/api/requests?limit=500&offset=19500")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        (last["returned"].as_u64(), &last["next_offset"]),
        (Some(500), &Value::Null)
    );
    assert_eq!(last["requests"][499]["ordinal"], 19_999);
    let oldest = &first["requests"][0];
    let id = url::form_urlencoded::byte_serialize(oldest["id"].as_str().unwrap().as_bytes())
        .collect::<String>();
    let located: Value = server
        .get(&format!("/api/requests?order=desc&limit=1&locate={id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(located["located"][oldest["id"].as_str().unwrap()], 19_999);
    let failed: Value = server
        .get("/api/requests?q=500&tab_id=1&limit=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        failed["matching"],
        (1..=20_000u64)
            .filter(|r| r % 100 == 0 && r % 4 == 0)
            .count()
    );
    let member = &oldest["members"][0];
    let detail: Value = server
        .get(&format!(
            "/api/events?session_id=1&process_id=7&request_id={}&category=network&after={}&limit={}",
            member["request_id"].as_str().unwrap(),
            oldest["first_offset"].as_str().unwrap(),
            member["records"]
        ))
        .await
        .json()
        .await
        .unwrap();
    let types = detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["type"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        types,
        ["request_started", "request_completed"],
        "the oldest request is read from its own offset"
    );
}

/// `wait_ms` holds the answer until the index has read what the store held
/// when the call came, so one read right after a write counts every request.
#[tokio::test]
async fn a_waiting_request_read_answers_over_everything_stored_at_the_call() {
    let server = Server::start().await;
    let route = "/api/requests";
    // The index has seen the store empty before the requests are written.
    let empty: Value = server
        .get("/api/requests?limit=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        (&empty["total"], &empty["index"]["complete"]),
        (&json!(0), &json!(true))
    );
    let store = jsonl(&(1..=300).map(metadata_event).collect::<Vec<_>>());
    server.file("events.jsonl", &store);
    let response = server.get("/api/requests?limit=1&wait_ms=20000").await;
    let bytes = assert_contract_response(response, "get", route, 200).await;
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["total"], 300, "{answer}");
    assert_eq!(answer["index"]["complete"], true);
    assert_eq!(answer["index"]["wait"]["timed_out"], false);
    assert_eq!(
        answer["index"]["wait"]["target_end"],
        store.len().to_string()
    );
    assert!(answer.get("incomplete").is_none(), "{answer}");
    for query in ["wait_ms=60001", "wait_ms=-1", "wait_ms=soon"] {
        let response = server.get(&format!("{route}?{query}")).await;
        assert_contract_response(response, "get", route, 400).await;
    }
}

/// Reads that wait share eight slots with `wait_for_events`. An index that is
/// there is not waited for, so its read is answered while all are taken.
#[tokio::test]
async fn a_ninth_waiting_read_is_refused_and_a_ready_one_is_not() {
    let server = Server::start().await;
    // Nine waits for events that never come. The first answer is the one
    // refusal, so the other eight hold every slot; reading the slots any
    // other way would take one from a wait that had not arrived yet.
    let mut waits = tokio::task::JoinSet::new();
    for _ in 0..9 {
        // 60 s is how long the eight hold their slots, far past the refusal
        // and the one read after it; the client allows that and the answer.
        let request = server
            .client
            .get(format!("{}/api/events/wait?timeout_ms=60000", server.url))
            .timeout(Duration::from_secs(90));
        waits.spawn(request.send());
    }
    let first = waits.join_next().await.unwrap().unwrap().unwrap();
    let bytes = assert_contract_response(first, "get", "/api/events/wait", 503).await;
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error["code"], "resource_limit");
    let text = error["error"].as_str().unwrap();
    assert!(text.starts_with("8 reads already wait"), "{text}");
    let response = server.get("/api/requests?wait_ms=20000").await;
    let bytes = assert_contract_response(response, "get", "/api/requests", 200).await;
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(answer["index"]["wait"]["timed_out"], false);
    // A read that does not wait needs no slot.
    assert_eq!(server.get("/api/requests").await.status(), 200);
    // Dropping the set ends the eight waits.
}
