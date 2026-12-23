//! The backend map guesses the server stack from header names, never values.
use crate::support::{Server, assert_contract_response, jsonl};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write as _;

fn event(sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]) -> Value {
    json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
        "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
        "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
        "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
        "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
        "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
}

fn target(text: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    (out[0], out[2], out[8]) = (2, 128, 2);
    out[4..8].copy_from_slice(&(text.len() as u32).to_le_bytes());
    out[12..12 + text.len()].copy_from_slice(text);
    out
}

/// A browser-source response block: status 200 from 104.16.1.1:443.
fn headers(block: &[u8]) -> Vec<u8> {
    let count = block.split(|byte| *byte == b'\n').count() as u32 - 1;
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5], headers[7]) = (2, 128, 1, 1, 4);
    headers[8..12].copy_from_slice(&count.to_le_bytes());
    headers[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    headers[20..22].copy_from_slice(&200u16.to_le_bytes());
    headers[22..24].copy_from_slice(&443u16.to_le_bytes());
    headers[24..28].copy_from_slice(&[104, 16, 1, 1]);
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    headers
}

/// The artifact that holds the block, named by event 4 as artifact 5.
fn headers_artifact(block: &[u8]) -> Value {
    let hash = hex::encode(Sha256::digest(block));
    json!({"protocol_version":1,"artifact_id":"5","session_id":"1","navigation_id":"0",
        "frame_id":"9","parent_artifact_id":"0","creator_event_id":"4","execution_context_id":"0",
        "capture_origin":"network_request","kind":"response_headers","url":"https://app.example.test/",
        "mime_type":"text/plain","byte_size":block.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")})
}

/// The backend map reads every row through the HAR joins: a response block's
/// headers and remote address name Vercel, Next.js and Cloudflare, cookies
/// match by name, and no credential or whole header value comes back. A
/// second read of the unchanged session answers 304 to its tag.
#[tokio::test]
async fn backend_map_guesses_the_stack_from_headers_without_values() {
    let server = Server::start().await;
    let block: &[u8] = b"Server: Vercel\r\nX-Vercel-Id: iad1::sfo1::abcde-1732560000000-feedface\r\nX-Powered-By: Next.js\r\nCF-Ray: 8e1b2c3d4e5f6a7b-SJC\r\nSet-Cookie: __cf_bm=BM-SECRET; path=/\r\n";
    let mut received = event(4, 17, "response_headers", 1, &headers(block));
    received["artifact_id"] = json!("5");
    let mut response = event(3, 17, "response_started", 1, b"text/html; protocol=h2");
    response["status_code"] = json!(200);
    let mut api = event(
        7,
        18,
        "response_started",
        6,
        b"application/json; protocol=h2",
    );
    api["status_code"] = json!(200);
    // A request Shields refused, and a script Shields ran under the page's URL.
    let mut refused = event(11, 19, "request_failed", 10, b"blocked_by_shields");
    refused["error_code"] = json!(-20);
    let events = vec![
        event(1, 17, "request_started", 0, b"GET app.example.test"),
        event(2, 17, "request_target", 1, &target(b"/")),
        response,
        received,
        event(5, 17, "request_completed", 3, b""),
        event(6, 18, "request_started", 0, b"GET app.example.test"),
        event(
            8,
            18,
            "request_target",
            6,
            &target(b"/api/users/42?expand=1"),
        ),
        api,
        event(9, 18, "request_completed", 7, b""),
        event(10, 19, "request_started", 0, b"GET ads.example.net"),
        refused,
    ];
    server.file("events.jsonl", &jsonl(&events));
    let hash = hex::encode(Sha256::digest(block));
    let artifact = headers_artifact(block);
    server.file(&format!("artifacts/blobs/{hash}.bin"), block);
    // A script is kept as a source artifact, not a response body; the map
    // reads it once for bundle signals. One on an unmapped host is not read.
    let script: &[u8] = b"window.next={version:\"14.2.3\",appDir:!0};";
    let script_hash = hex::encode(Sha256::digest(script));
    let other: &[u8] = b"window.next={version:\"9.9.9\"};";
    let other_hash = hex::encode(Sha256::digest(other));
    let script_artifact = |id: &str, host: &str, hash: &str, bytes: &[u8]| {
        json!({"protocol_version":1,"artifact_id":id,
        "session_id":"1","navigation_id":"0","frame_id":"9","parent_artifact_id":"0","creator_event_id":"3",
        "execution_context_id":"0","capture_origin":"network_response","kind":"javascript",
        "url":format!("https://{host}/_next/static/chunks/main.js"),"mime_type":"application/javascript",
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
    };
    server.file(&format!("artifacts/blobs/{script_hash}.bin"), script);
    server.file(&format!("artifacts/blobs/{other_hash}.bin"), other);
    let injected: &[u8] = b"window.next={version:\"1.2.3\"};";
    let injected_hash = hex::encode(Sha256::digest(injected));
    server.file(&format!("artifacts/blobs/{injected_hash}.bin"), injected);
    let added = |id: &str, origin: &str| {
        let mut added = script_artifact(id, "app.example.test", &injected_hash, injected);
        added["capture_origin"] = json!(origin);
        added["execution_context_id"] = json!("3");
        added
    };
    server.file(
        "artifacts/manifest.jsonl",
        format!(
            "{}\n{}\n{artifact}\n{}\n{}\n",
            added("8", "shields_injected"),
            added("9", "stack_script"),
            script_artifact("6", "app.example.test", &script_hash, script),
            script_artifact("7", "elsewhere.test", &other_hash, other)
        )
        .as_bytes(),
    );
    let route = "/api/backend-map";
    // A map holds the rows the request index has folded.
    server.wait_for_index().await;
    let response = server.get(route).await;
    assert_eq!(response.status(), 200);
    let tag = response.headers()["etag"].to_str().unwrap().to_owned();
    let bytes = assert_contract_response(response, "get", route, 200).await;
    let map: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(map["coverage"]["complete"], true, "{}", map["coverage"]);
    assert_eq!(map["coverage"]["rows"], 3, "{}", map["coverage"]);
    let text = map.to_string();
    assert!(!text.contains("BM-SECRET"), "{text}");
    assert!(!text.contains("1732560000000"), "{text}");
    assert_eq!(map["format"], "reb-backend-map-v1");
    assert_eq!(map["network_requests"], 0);
    let find = |id: &str| {
        map["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|technology| technology["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {id}: {text}"))
    };
    let vercel = find("vercel");
    assert_eq!(vercel["confidence"], 100);
    assert_eq!(vercel["details"]["edge_region"][0]["value"], "iad1");
    let header = &vercel["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| signal["signal_id"] == "vercel.x-vercel-id")
        .unwrap()["hosts"][0];
    assert_eq!(header["first"]["header"], "X-Vercel-Id");
    assert_eq!(header["party"], "first_party");
    assert_eq!(find("nextjs")["basis"], "direct");
    assert_eq!(
        find("nextjs")["details"]["version"],
        json!([{"value": "14.2.3", "count": 1}])
    );
    assert_eq!(map["coverage"]["scripts_read"], 1);
    assert_eq!(map["coverage"]["shields_scripts_left_out"], 2);
    assert_eq!(map["coverage"]["shields_blocked_entries"], 1);
    let har = server.get("/api/requests/har").await;
    let har = assert_contract_response(har, "get", "/api/requests/har", 200).await;
    let har: Value = serde_json::from_slice(&har).unwrap();
    let marks: Vec<&Value> = har["log"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["_reb"]["shields"])
        .collect();
    assert_eq!(json!(marks), json!([null, null, "blocked"]));
    assert_eq!(find("react")["basis"], "implied");
    let cloudflare = find("cloudflare");
    assert_eq!(cloudflare["details"]["pop"][0]["value"], "SJC");
    assert!(
        cloudflare["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["on"] == "remote_address")
    );
    assert!(
        cloudflare["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["on"] == "cookie")
    );
    let host = &map["hosts"][0];
    assert_eq!(host["host"], "app.example.test");
    assert_eq!(host["role"], "document");
    assert_eq!(
        host["addresses"][0],
        json!({"address": "104.16.1.1", "count": 1, "ranges": ["cloudflare"]})
    );
    let routes = host["routes"].as_array().unwrap();
    let users = routes
        .iter()
        .find(|route| route["template"] == "/api/users/{int}")
        .unwrap();
    assert_eq!(users["query_keys"], json!(["expand"]));
    assert_eq!(users["api_style"], "json");
    assert_eq!(map["coverage"]["entries_with_response_headers"], 1);
    assert_eq!(map["coverage"]["credential_values_dropped"], 1);

    let unchanged = server
        .client
        .get(format!("{}{route}", server.url))
        .header("if-none-match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(unchanged.status(), 304);
    let refused = server.get(&format!("{route}?credential_values=1")).await;
    assert_contract_response(refused, "get", route, 400).await;
}

/// A caller that bounds its wait is told how far the map is. The map goes on
/// without that caller, and the next one with the same selection gets it, whole
/// although the request index was behind, and marked when the session has
/// recorded more since.
#[tokio::test]
async fn a_bounded_wait_reports_progress_and_the_next_one_collects_the_map() {
    let server = Server::start().await;
    let requests = |first: u64, count: u64| -> Vec<Value> {
        (first..first + count)
            .flat_map(|request| {
                let start = request * 2 - 1;
                [
                    event(
                        start,
                        request,
                        "request_started",
                        0,
                        b"GET app.example.test",
                    ),
                    event(start + 1, request, "request_completed", start, b""),
                ]
            })
            .collect()
    };
    const ROWS: u64 = 4_000;
    server.file("events.jsonl", &jsonl(&requests(1, ROWS)));
    let route = "/api/backend-map";
    let get = async |query: &str| -> (u16, Value) {
        let response = server.get(&format!("{route}?{query}")).await;
        let status = response.status().as_u16();
        let bytes = assert_contract_response(response, "get", route, status).await;
        (status, serde_json::from_slice(&bytes).unwrap())
    };
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(5));
    // The map reads the rows once it has read the index to its end.
    let mut seen = Vec::new();
    while seen.last() != Some(&json!("requests")) {
        let (status, running) = get("wait_ms=0").await;
        assert_eq!((status, &running["status"]), (202, &json!("running")));
        let progress = &running["progress"];
        assert_eq!(
            progress["phases"],
            json!(["request_index", "requests", "scripts"])
        );
        if progress["phase"] == "requests" {
            assert_eq!(progress["total"], ROWS);
        }
        seen.push(progress["phase"].clone());
        pause().await;
    }
    // Another selection is another map, and says nothing of this one.
    assert_eq!(get("wait_ms=0&domain=nowhere.test").await.0, 202);
    // The recorder only ever appends.
    std::fs::OpenOptions::new()
        .append(true)
        .open(server.root.path().join("events.jsonl"))
        .and_then(|mut store| store.write_all(&jsonl(&requests(ROWS + 1, 1))))
        .unwrap();
    let collect = async || -> Value {
        loop {
            let (status, answer) = get("wait_ms=60000").await;
            if status == 200 {
                return answer;
            }
            assert_eq!(status, 202, "{answer}");
        }
    };
    let earlier = collect().await;
    assert_eq!(earlier["store_changed"], true, "{}", earlier["coverage"]);
    assert!(earlier["analyzed_up_to_ms"].as_u64().unwrap() > 0);
    assert_eq!(earlier["coverage"]["rows"], ROWS);
    assert_eq!(earlier["coverage"]["complete"], true);
    let current = collect().await;
    assert!(current.get("store_changed").is_none());
    assert_eq!(current["coverage"]["rows"], ROWS + 1);
    // Kept, so asked again it is there without a wait, for either caller.
    assert_eq!(get("wait_ms=0").await, (200, current.clone()));
    assert_eq!(get("").await, (200, current));
    // What cannot be mapped is an answer, not a wait.
    assert_eq!(get("wait_ms=60000&rows=none").await.0, 404);
    assert_eq!(get("wait_ms=x").await.0, 400);
}

/// A session grows while it is mapped, so a map takes over what the last one
/// read of rows and scripts that are the same, and what had not arrived yet is
/// looked for again.
#[tokio::test]
async fn a_map_of_a_session_that_grows_reads_only_what_is_new() {
    let server = Server::start().await;
    let append = |file: &str, records: &[Value]| {
        std::fs::OpenOptions::new()
            .append(true)
            .open(server.root.path().join(file))
            .and_then(|mut store| store.write_all(&jsonl(records)))
            .unwrap();
    };
    let map = async || -> Value {
        server.wait_for_index().await;
        let response = server.get("/api/backend-map").await;
        let bytes = assert_contract_response(response, "get", "/api/backend-map", 200).await;
        serde_json::from_slice(&bytes).unwrap()
    };
    let names = |map: &Value| -> Vec<String> {
        let technologies = map["technologies"].as_array().unwrap();
        let named = technologies.iter().filter(|one| one["basis"] == "direct");
        named
            .map(|one| one["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let block: &[u8] = b"X-Vercel-Id: iad1::sfo1::abcde-1732560000000-feedface\r\n";
    let mut received = event(4, 17, "response_headers", 1, &headers(block));
    received["artifact_id"] = json!("5");
    let mut response = event(3, 17, "response_started", 1, b"text/html; protocol=h2");
    response["status_code"] = json!(200);
    let others = |from: u64, count: u64| -> Vec<Value> {
        let start = b"GET api.example.test";
        (from..from + count)
            .map(|id| event(id, id + 100, "request_started", 0, start))
            .collect()
    };
    let mut events = vec![
        event(1, 17, "request_started", 0, b"GET app.example.test"),
        event(2, 17, "request_target", 1, &target(b"/")),
        response,
        received,
        event(5, 17, "request_completed", 3, b""),
    ];
    // Rows are kept 32 together, and the ones of a full part stay as they are.
    events.extend(others(6, 40));
    server.file("events.jsonl", &jsonl(&events));
    server.file("artifacts/manifest.jsonl", b"");
    // The block is named by its event before the receiver has written it.
    let first = map().await;
    assert_eq!(names(&first), Vec::<String>::new());
    assert_eq!(first["coverage"]["entries_with_response_headers"], 0);
    let artifact = headers_artifact(block);
    let blob = format!("artifacts/{}", artifact["content_path"].as_str().unwrap());
    server.file(&blob, block);
    append("artifacts/manifest.jsonl", &[artifact]);
    let arrived = map().await;
    assert_eq!(names(&arrived), ["vercel", "cloudflare"]);
    // Only a map that reads the old row again would miss its block now.
    std::fs::remove_file(server.root.path().join(&blob)).unwrap();
    append("events.jsonl", &others(46, 100));
    let grown = map().await;
    assert_eq!(names(&grown), ["vercel", "cloudflare"]);
    assert_eq!(grown["coverage"]["entries_with_response_headers"], 1);
    assert_eq!(grown["coverage"]["rows"], 141);
    let host = |name: &str| -> &Value {
        let hosts = grown["hosts"].as_array().unwrap();
        hosts.iter().find(|one| one["host"] == name).unwrap()
    };
    assert_eq!(host("app.example.test")["rows"], 1);
    assert_eq!(host("api.example.test")["rows"], 140);
    // The part that was kept also says whose address the host had.
    let address = &host("app.example.test")["addresses"][0];
    assert_eq!(address["ranges"], json!(["cloudflare"]));
}
