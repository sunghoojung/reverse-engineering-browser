//! Event reads: filters, decoded Wasm and JavaScript invocation records,
//! event waits and the capped event window.
//! The capped window's network events and capture totals are in `polling.rs`.
use crate::support::{Server, assert_contract_response, jsonl, metadata_event, window_event};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

#[tokio::test]
async fn filtered_event_pages_select_exact_records_and_reject_unknown_filters() {
    let server = Server::start().await;
    let mut events = Vec::new();
    for sequence in 1..=30u64 {
        let mut event = window_event(sequence, "vm", "wasm_dispatch_observation", "");
        if sequence % 3 == 0 {
            event = window_event(sequence, "wasm", "module_compiled", "");
        }
        event["frame_id"] = json!((sequence % 2).to_string());
        events.push(event);
    }
    let bytes = jsonl(&events);
    server.file("events.jsonl", &bytes);
    let server = &server;
    let read = |path: String| async move {
        let response = server.get(&path).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", "/api/events", status).await;
        (status, serde_json::from_slice::<Value>(&bytes).unwrap())
    };
    let sequences = |page: &Value| {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                event["sequence_number"]
                    .as_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let (status, newest) =
        read("/api/events?type=wasm_dispatch_observation&frame_id=1&limit=3".into()).await;
    assert_eq!(status, 200);
    // Odd sequences are frame 1; multiples of three are module_compiled.
    assert_eq!(sequences(&newest), vec![23, 25, 29]);
    assert_eq!(
        newest["query"]["filters"],
        json!({"type":["wasm_dispatch_observation"],"frame_id":"1"})
    );
    assert_eq!(newest["query"]["direction"], "backward");
    assert_eq!(newest["query"]["limited"], true);
    assert_eq!(newest["network_events"], json!([]));
    assert_eq!(newest["event_window"]["scope"], "bounded_range");
    let before = newest["query"]["next_before"].as_str().unwrap().to_owned();
    let (_, older) = read(format!(
        "/api/events?type=wasm_dispatch_observation&frame_id=1&limit=3&before={before}"
    ))
    .await;
    assert_eq!(sequences(&older), vec![13, 17, 19]);
    let (_, forward) = read("/api/events?category=wasm&after=0&limit=4".into()).await;
    assert_eq!(sequences(&forward), vec![3, 6, 9, 12]);
    let after = forward["query"]["next_after"].as_str().unwrap().to_owned();
    let (_, rest) = read(format!("/api/events?category=wasm&after={after}&limit=100")).await;
    assert_eq!(sequences(&rest), vec![15, 18, 21, 24, 27, 30]);
    assert_eq!(rest["query"]["next_after"], bytes.len().to_string());
    assert_eq!(rest["query"]["limited"], false);
    let (_, timed) = read("/api/events?since_ns=5000&until_ns=8000".into()).await;
    assert_eq!(sequences(&timed), vec![5, 6, 7]);
    for bad in [
        "/api/events?types=gap",
        "/api/events?type=Gap",
        "/api/events?frame_id=01",
        "/api/events?after=1",
        "/api/events?after=0&before=0",
        &format!("/api/events?before={}", bytes.len() + 1),
    ] {
        let (status, error) = read(bad.to_owned()).await;
        assert_eq!(status, 400, "{bad}");
        assert_eq!(error["code"], "invalid_request", "{bad}");
    }
    // The unfiltered polling window is unchanged by the filtered path.
    let (_, window) = read("/api/events?limit=2".into()).await;
    assert!(window.get("query").is_none());
    assert_eq!(sequences(&window), vec![29, 30]);
}

/// An empty page of a misspelled name would read as "none were captured", so
/// the name is refused with the ones there are. A name that only a recording
/// of another version holds stays readable, and one this version writes finds
/// nothing in a store without it.
#[tokio::test]
async fn a_filter_name_that_no_record_can_have_is_refused_with_the_names() {
    let server = Server::start().await;
    let read = async |path: &str, status: u16| {
        let route = path.split_once('?').unwrap().0;
        let response = server.get(path).await;
        let bytes = assert_contract_response(response, "get", route, status).await;
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let wait = |filter: &str| format!("/api/events/wait?{filter}&after=0&timeout_ms=1");
    let refused = async |path: &str, says: &[&str]| {
        let error = read(path, 400).await;
        assert_eq!(error["code"], "invalid_request", "{path}");
        let text = error["error"].as_str().unwrap();
        for says in says {
            assert!(text.contains(says), "{path}: {text}");
        }
        assert!(!text.contains("request_start,"), "{path}: {text}");
    };
    // Also before anything was captured.
    refused("/api/events?type=request_start", &["request_started"]).await;
    server.file(
        "events.jsonl",
        &jsonl(&[
            window_event(1, "network", "request_started", ""),
            window_event(2, "later_category", "later_type", ""),
        ]),
    );
    for path in [
        "/api/events?type=request_start",
        "/api/events?type=request_started,request_start",
        &wait("type=request_start"),
    ] {
        refused(
            path,
            &["Unknown type.", "request_started", "gap", "later_type"],
        )
        .await;
    }
    for path in ["/api/events?category=net", &wait("category=net")] {
        refused(path, &["Unknown category.", "network", "later_category"]).await;
    }
    for (path, count) in [
        ("/api/events?type=request_started", 1),
        ("/api/events?type=gap", 0),
        ("/api/events?type=later_type,request_started", 2),
        ("/api/events?category=later_category", 1),
        (&wait("type=later_type"), 1),
    ] {
        let page = read(path, 200).await;
        assert_eq!(page["events"].as_array().unwrap().len(), count, "{path}");
    }
}

#[tokio::test]
async fn get_events_returns_decoded_wasm_observations_without_a_workspace() {
    let server = Server::start().await;
    let mut dispatch = [0u8; 128];
    dispatch[0] = 2;
    dispatch[2] = 128;
    for (at, value) in [(4, 3u32), (8, 48), (12, 9), (16, 2), (20, 7), (28, 99)] {
        dispatch[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    dispatch[24] = 2;
    let mut indirect = [0u8; 128];
    indirect[0] = 2;
    indirect[2] = 128;
    for (at, value) in [(4, 4u32), (8, 64), (12, 1), (16, 13), (24, 2), (28, 1)] {
        indirect[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    indirect[32] = 3;
    let mut malformed = dispatch;
    malformed[80] = 1;
    let dispatch_hex = hex::encode(dispatch);
    let indirect_hex = hex::encode(indirect);
    let malformed_hex = hex::encode(malformed);
    let observation = |sequence, kind: &str, payload: &[u8]| {
        let mut event = metadata_event(sequence);
        event["category"] = json!("vm");
        event["type"] = json!(kind);
        event["artifact_id"] = json!("9");
        event["request_id"] = json!("0");
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(payload.len());
        event
    };
    server.file(
        "events.jsonl",
        &jsonl(&[
            observation(1, "wasm_dispatch_observation", &dispatch),
            observation(2, "wasm_indirect_observation", &indirect),
            observation(3, "wasm_dispatch_observation", &malformed),
            window_event(4, "vm", "module_compiled", ""),
        ]),
    );
    assert!(!server.root.path().join("artifacts/manifest.jsonl").exists());
    assert!(!server.root.path().join("analysis").exists());
    let response = server
        .get("/api/events?type=wasm_dispatch_observation,wasm_indirect_observation&limit=10")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events", 200).await;
    let page: Value = serde_json::from_slice(&bytes).unwrap();
    let by_sequence = |sequence: &str| {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
            .clone()
    };
    let decoded = by_sequence("1");
    assert_eq!(decoded["payload"], dispatch_hex);
    assert_eq!(
        decoded["wasm_observation"],
        json!({"status":"decoded","function_index":3,"module_byte_offset":48,"selector":9,
            "table_count":2,"sample_index":7,"js_invocation_state":2,"js_invocation_id":99})
    );
    let named = by_sequence("2");
    assert_eq!(named["payload"], indirect_hex);
    assert_eq!(named["wasm_observation"]["resolution"], "out-of-bounds");
    assert!(named["wasm_observation"]["resolution"].is_string());
    assert_eq!(
        named["wasm_observation"],
        json!({"status":"decoded","function_index":4,"module_byte_offset":64,"table_index":1,
            "slot":13,"callee_function_index":0,"resolution":"out-of-bounds","sample_index":1,
            "js_invocation_state":3,"js_invocation_id":0})
    );
    let invalid = by_sequence("3");
    assert_eq!(invalid["payload"], malformed_hex);
    assert_eq!(invalid["wasm_observation"], json!({"status": "invalid"}));
    assert_eq!(invalid["wasm_observation"].as_object().unwrap().len(), 1);
    let window: Value = server
        .get("/api/events?limit=10")
        .await
        .json()
        .await
        .unwrap();
    let find = |sequence: &str| {
        window["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
    };
    assert_eq!(find("2")["wasm_observation"], named["wasm_observation"]);
    assert_eq!(find("3")["wasm_observation"], json!({"status": "invalid"}));
    assert_eq!(find("3")["wasm_observation"].as_object().unwrap().len(), 1);
    assert!(find("4").get("wasm_observation").is_none());
    let response = server
        .get("/api/events/wait?type=wasm_dispatch_observation,wasm_indirect_observation&after=0&timeout_ms=1&limit=10")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    let waited: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(waited["wait"]["timed_out"], false);
    let waited_event = |sequence: &str| {
        waited["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["sequence_number"] == sequence)
            .unwrap()
    };
    assert_eq!(
        waited_event("1")["wasm_observation"],
        decoded["wasm_observation"]
    );
    assert_eq!(
        waited_event("2")["wasm_observation"],
        named["wasm_observation"]
    );
    assert_eq!(
        waited_event("3")["wasm_observation"],
        json!({"status": "invalid"})
    );
    assert_eq!(
        waited_event("3")["wasm_observation"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert!(waited["events"].as_array().unwrap().iter().all(|event| {
        event["type"] == "wasm_dispatch_observation" || event["type"] == "wasm_indirect_observation"
    }));
    assert!(!server.root.path().join("artifacts/manifest.jsonl").exists());
    assert!(!server.root.path().join("analysis").exists());
}

#[tokio::test]
async fn get_events_decodes_js_invocations_and_names_the_armed_site_key() {
    // The session armed one site; its key is what start records carry.
    let directory = tempfile::tempdir().unwrap();
    let source = "window.hsw=function(aGh){return aGh};";
    let anchor = source.find("(aGh").unwrap() as u32;
    let units = source
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>();
    let source_sha256: [u8; 32] = Sha256::digest(&units).into();
    let file = format!(
        r#"{{"sites":[{{"anchor_offset":{anchor},"artifact_id":"3","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}],"version":1}}"#,
        hex::encode(Sha256::digest(source.as_bytes())),
        units.len() / 2,
        hex::encode(source_sha256)
    );
    let store = directory.path().join("js-invocation-sites-v1.json");
    std::fs::write(&store, &file).unwrap();
    std::fs::write(
        directory.path().join("js-invocation-sites-v1.labels.json"),
        json!({"version":1,"sites":[{"anchor_offset":anchor,"label":"window.hsw",
            "session_id":"1","source_sha256":hex::encode(source_sha256),
            "source_url":"https://example.test/source.js"}]})
        .to_string(),
    )
    .unwrap();
    let armed = directory.path().join("armed.json");
    std::fs::write(&armed, &file).unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
    ])
    .await;

    let header = |p: &mut [u8; 128]| {
        p[0] = 1;
        p[2] = 128;
    };
    let mut start = [0u8; 128];
    header(&mut start);
    start[6] = 1;
    start[8..12].copy_from_slice(&17u32.to_le_bytes());
    start[12..16].copy_from_slice(&anchor.to_le_bytes());
    start[16..20].copy_from_slice(&((units.len() / 2) as u32).to_le_bytes());
    start[20..24].copy_from_slice(&12u32.to_le_bytes());
    start[28] = 3;
    start[30] = 9;
    start[32] = 3;
    start[72..104].copy_from_slice(&source_sha256);
    start[104..112].copy_from_slice(&u64::MAX.to_le_bytes());
    let mut settle = [0u8; 128];
    header(&mut settle);
    (settle[5], settle[6], settle[7]) = (1, 3, 3);
    settle[8..12].copy_from_slice(&12u32.to_le_bytes());
    settle[12..16].copy_from_slice(&3u32.to_le_bytes());
    (settle[16], settle[17]) = (1, 1);
    settle[20..24].copy_from_slice(&3u32.to_le_bytes());
    settle[24..32].copy_from_slice(&0x1234u64.to_le_bytes());
    let value_sha256 = Sha256::digest(b"tok");
    settle[32..64].copy_from_slice(&value_sha256);
    settle[64..72].copy_from_slice(&u64::MAX.to_le_bytes());
    let mut inside = [0u8; 128];
    header(&mut inside);
    inside[4] = 2;
    inside[8..12].copy_from_slice(&12u32.to_le_bytes());
    let mut unknown = [0u8; 128];
    header(&mut unknown);
    unknown[4] = 3;
    let mut reserved = start;
    reserved[120] = 1;
    let record = |sequence, kind: &str, request: &str, payload: &[u8; 128]| {
        let mut event = metadata_event(sequence);
        event["category"] = json!("vm");
        event["type"] = json!(kind);
        event["navigation_id"] = json!("0");
        event["frame_id"] = json!("6");
        event["request_id"] = json!(request);
        event["payload"] = json!(hex::encode(payload));
        event["payload_size"] = json!(128);
        event
    };
    let records = [
        record(1, "js_invocation_start", "0", &start),
        record(2, "js_invocation_request", "31", &inside),
        record(3, "js_invocation_request", "32", &unknown),
        record(4, "js_invocation_settle", "0", &settle),
        record(5, "js_invocation_start", "0", &reserved),
        window_event(6, "vm", "module_compiled", ""),
    ];
    server.file("events.jsonl", &jsonl(&records));
    // The decoder's unit tests check every field; each page puts its object
    // beside the stored payload.
    let kinds = [
        Some("start"),
        Some("request"),
        Some("request"),
        Some("settle"),
        None,
    ];
    let check = |page: &Value, label: &str| {
        let events = page["events"].as_array().unwrap();
        for (index, kind) in kinds.iter().enumerate() {
            let sequence = (index + 1).to_string();
            let event = events
                .iter()
                .find(|event| event["sequence_number"] == sequence.as_str())
                .unwrap_or_else(|| panic!("{label} {sequence}"));
            let decoded = &event["js_invocation"];
            match kind {
                Some(kind) => assert_eq!(
                    (&decoded["status"], &decoded["kind"]),
                    (&json!("decoded"), &json!(kind)),
                    "{label} {sequence}"
                ),
                None => assert_eq!(decoded, &json!({"status": "invalid"}), "{label}"),
            }
            assert_eq!(event["payload"], records[index]["payload"], "{label}");
        }
    };

    let filtered =
        "/api/events?type=js_invocation_start,js_invocation_settle,js_invocation_request&limit=10";
    let page: Value = serde_json::from_slice(
        &assert_contract_response(server.get(filtered).await, "get", "/api/events", 200).await,
    )
    .unwrap();
    assert_eq!(page["count"], 5);
    assert_eq!(page["query"]["returned"], 5);
    check(&page, "filtered");
    let waited: Value = serde_json::from_slice(
        &assert_contract_response(
            server
                .get(&format!(
                    "/api/events/wait?{}&after=0&timeout_ms=1",
                    filtered.split_once('?').unwrap().1
                ))
                .await,
            "get",
            "/api/events/wait",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(waited["wait"]["timed_out"], false);
    check(&waited, "waited");
    // The unfiltered polling window keeps its shape and adds the same objects.
    let window: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/events?limit=10").await,
            "get",
            "/api/events",
            200,
        )
        .await,
    )
    .unwrap();
    assert!(window.get("query").is_none());
    assert_eq!(window["count"], 6);
    check(&window, "window");
    let other = window["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["type"] == "module_compiled")
        .unwrap();
    assert!(other.get("js_invocation").is_none());

    // A slot's label is a lookup: the armed site with the same key.
    let sites: Value = serde_json::from_slice(
        &assert_contract_response(
            server.get("/api/js-invocation-sites").await,
            "get",
            "/api/js-invocation-sites",
            200,
        )
        .await,
    )
    .unwrap();
    let started = &page["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["sequence_number"] == "1")
        .unwrap()["js_invocation"];
    let site = &sites["session"]["sites"][started["site_slot"].as_u64().unwrap() as usize];
    assert_eq!(site["source_sha256"], started["source_sha256"]);
    assert_eq!(site["anchor_offset"], started["anchor_offset"]);
    assert_eq!(site["label"], "window.hsw");
}

#[tokio::test]
async fn event_waits_return_new_matches_or_time_out() {
    let server = Server::start().await;
    let events = vec![window_event(1, "wasm", "module_compiled", "")];
    server.file("events.jsonl", &jsonl(&events));
    let started = Instant::now();
    let response = server
        .get("/api/events/wait?type=module_compiled&timeout_ms=300")
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    let timed_out: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(timed_out["wait"]["timed_out"], true);
    assert_eq!(timed_out["count"], 0);
    let cursor = timed_out["query"]["next_after"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(cursor, jsonl(&events).len().to_string());
    let path = server.root.path().join("events.jsonl");
    let writer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut more = jsonl(&[
            window_event(2, "canvas", "api_call", ""),
            window_event(3, "wasm", "module_compiled", ""),
        ]);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.append(&mut more);
        std::fs::write(&path, bytes).unwrap();
    });
    let response = server
        .get(&format!(
            "/api/events/wait?type=module_compiled&after={cursor}&timeout_ms=10000"
        ))
        .await;
    let bytes = assert_contract_response(response, "get", "/api/events/wait", 200).await;
    writer.await.unwrap();
    let found: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(found["wait"]["timed_out"], false);
    assert_eq!(found["events"][0]["sequence_number"], "3");
    assert_eq!(found["event_window"]["scan_start"], cursor);
    let replay: Value = server
        .get("/api/events/wait?type=module_compiled&after=0&timeout_ms=1")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(replay["count"], 2);
    for bad in [
        "/api/events/wait?timeout_ms=0",
        "/api/events/wait?timeout_ms=60001",
        "/api/events/wait?before=0",
        "/api/events/wait?wait=1",
    ] {
        let response = server.get(bad).await;
        assert_contract_response(response, "get", "/api/events/wait", 400).await;
    }
}

#[tokio::test]
async fn event_window_retains_all_network_outcomes_independently() {
    let server = Server::start().await;
    let kinds = [
        "request_initiated",
        "request_started",
        "request_redirected",
        "response_started",
        "response_completed",
        "request_completed",
        "request_failed",
    ];
    let mut records: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| window_event(index as u64 + 1, "network", kind, "GET fixture.local"))
        .collect();
    for sequence in 8..=5010 {
        records.push(window_event(sequence, "canvas", "api_call", "draw"));
    }
    server.file("events.jsonl", &jsonl(&records));
    let response = server.get("/api/events?limit=5000").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["events"].as_array().unwrap().len(), 5000);
    let network = body["network_events"]
        .as_array()
        .expect("Traffic needs its independent lifecycle window");
    assert_eq!(network.len(), kinds.len());
    for (event, kind) in network.iter().zip(kinds) {
        assert_eq!(event["type"], kind);
    }
}

#[tokio::test]
async fn event_window_large_store_counts_only_the_declared_tail() {
    use std::io::Write;
    let server = Server::start().await;
    let path = server.root.path().join("events.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&jsonl(&[window_event(1, "canvas", "gap", "280")]))
        .unwrap();
    // Blank, bounded JSONL lines are valid separators. The old marker is over
    // 64 MiB behind the newest lifecycle outcome and must not affect totals.
    let mut block = vec![b' '; 4096];
    block[4095] = b'\n';
    for _ in 0..16_384 {
        file.write_all(&block).unwrap();
    }
    file.write_all(&jsonl(&[window_event(
        300,
        "network",
        "request_failed",
        "fixture.local",
    )]))
    .unwrap();
    drop(file);
    let response = server.get("/api/events?limit=1").await;
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["event_window"]["scope"], "bounded_tail");
    assert_ne!(body["event_window"]["scan_start"], "0");
    assert_eq!(body["event_window"]["events_limited"], false);
    assert_eq!(body["event_window"]["network_events_limited"], false);
    assert_eq!(body["events"][0]["sequence_number"], "300");
    assert_eq!(body["network_events"][0]["type"], "request_failed");
    assert_eq!(body["queue_drops"], "0");
    assert_eq!(body["sequence_gaps"], "0");
}
