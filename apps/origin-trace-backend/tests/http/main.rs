//! HTTP integration tests of the Origin Trace backend. They stay one test
//! binary (`--test http`), linked once, with one child module per topic
//! beside this file. The shared backend harness and fixtures are in
//! support.rs and its children.
mod analysis_catalog;
mod analyst;
mod api_collection;
mod artifacts;
mod browser_control;
mod capture;
mod cli;
mod decoder;
mod deobfuscator_worker;
mod events;
mod evidence_comparison;
mod evidence_export;
mod evidence_export_integrity;
mod evidence_package;
mod float32;
mod graph_layout;
mod js_invocation_sites;
mod openapi_contract;
mod openapi_responses;
mod origin_trace;
mod owned_vm;
mod polling;
mod requests;
mod retired_cdp;
mod session;
mod session_summary;
mod source_facts;
mod source_format;
mod support;
mod transport;
mod vm_analysis;
mod vm_lexical;
mod vm_workspace;
mod wasm_analysis;
mod wasm_inspection;
mod wasm_names;
mod wasm_runs;
mod workspace_lease;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use support::{Server, assert_contract_response, assert_schema, jsonl, specification};

// The JavaScript worker re-runs this harness with `--ignored --exact
// __reb_javascript_worker`, so the entry stays at the crate root, where its
// test path is the bare name.
origin_trace_backend::javascript_worker_test_entry!();

#[tokio::test]
async fn js_invocation_live_session_follows_the_saved_set_in_a_stable_slot_table() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("js-invocation-sites-v1.json");
    let source = "window.a=function(x){};window.b=function(y){};window.c=function(z){};";
    let units = source
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>();
    let site = |name: &str| {
        let anchor = source.find(&format!("({name})")).unwrap();
        format!(
            r#"{{"anchor_offset":{anchor},"artifact_id":"3","artifact_sha256":"{}","byte_offset":{anchor},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            hex::encode(Sha256::digest(source.as_bytes())),
            units.len() / 2,
            hex::encode(Sha256::digest(&units))
        )
    };
    let slot = |name: &str, armed: bool| {
        let entry = site(name);
        let at = entry.find(r#""artifact_id""#).unwrap();
        format!(r#"{}"armed":{armed},{}"#, &entry[..at], &entry[at..])
    };
    let v1 = |names: &[&str]| {
        format!(
            r#"{{"sites":[{}],"version":1}}"#,
            names
                .iter()
                .map(|name| site(name))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let v2 = |slots: &[(&str, bool)]| {
        format!(
            r#"{{"sites":[{}],"version":2}}"#,
            slots
                .iter()
                .map(|(name, armed)| slot(name, *armed))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    std::fs::write(&store, v1(&["x", "y"])).unwrap();
    // The launcher's private copy and the generation file Brave polls.
    let armed = directory.path().join("armed.json");
    let generation = directory.path().join("generation");
    std::fs::write(&armed, v1(&["x", "y"])).unwrap();
    std::fs::write(&generation, "0\n").unwrap();
    let server = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
        "--js-invocation-session-generation".into(),
        generation.display().to_string(),
    ])
    .await;
    let list = || async {
        serde_json::from_slice::<Value>(
            &assert_contract_response(
                server.get("/api/js-invocation-sites").await,
                "get",
                "/api/js-invocation-sites",
                200,
            )
            .await,
        )
        .unwrap()
    };
    let published = || {
        (
            std::fs::read_to_string(&armed).unwrap(),
            std::fs::read_to_string(&generation).unwrap(),
        )
    };
    let slots = |set: &Value| {
        set["session"]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| slot["armed"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    // The saved set equals the startup table, so nothing is published.
    let first = list().await;
    assert_eq!(first["session"]["live"], true);
    assert_eq!(first["session"]["count"], 2);
    assert_eq!(first["session"]["revision"], 0);
    assert!(
        first["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("This capture arms")
    );
    assert_eq!(published(), (v1(&["x", "y"]), "0\n".into()));

    // Removing disarms its slot in place; slot 1 keeps its site.
    let source_sha256 = first["sites"][1]["site"]["source_sha256"].clone();
    let anchor_y = first["sites"][1]["site"]["anchor_offset"].clone();
    let removed = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"remove","source_sha256":source_sha256,"anchor_offset":anchor_y}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&removed["set"]), [true, false]);
    assert_eq!(removed["set"]["session"]["count"], 1);
    assert_eq!(removed["set"]["sites"][0]["armed_in_capture"], true);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false)]), "1\n".into())
    );

    // Another writer's change reaches the capture at the next listing: a new
    // site takes the next slot and a returning one its old slot.
    std::fs::write(&store, v1(&["z", "y"])).unwrap();
    let revised = list().await;
    assert_eq!(slots(&revised), [false, true, true]);
    assert_eq!(revised["session"]["revision"], 2);
    assert_eq!(
        published(),
        (v2(&[("x", false), ("y", true), ("z", true)]), "2\n".into())
    );
    // An unchanged set publishes nothing.
    list().await;
    assert_eq!(published().1, "2\n");

    // Clearing disarms every slot and keeps them.
    let cleared = serde_json::from_slice::<Value>(
        &assert_contract_response(
            server
                .action(
                    "/api/js-invocation-sites/actions",
                    json!({"action":"clear","confirm":true}),
                )
                .await,
            "post",
            "/api/js-invocation-sites/actions",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(slots(&cleared["set"]), [false, false, false]);
    assert_eq!(cleared["set"]["session"]["count"], 0);
    assert_eq!(
        published(),
        (
            v2(&[("x", false), ("y", false), ("z", false)]),
            "3\n".into()
        )
    );

    // A table that cannot be published is reported, the capture keeps the
    // table it has, and the next listing retries.
    std::fs::remove_file(&generation).unwrap();
    std::fs::create_dir(&generation).unwrap();
    std::fs::write(&store, v1(&["x"])).unwrap();
    let failed = list().await;
    assert!(
        failed["session"]["revision_error"]
            .as_str()
            .unwrap()
            .contains("could not follow"),
        "{failed}"
    );
    assert_eq!(slots(&failed), [false, false, false]);
    assert_eq!(failed["sites"][0]["armed_in_capture"], false);
    std::fs::remove_dir(&generation).unwrap();
    let recovered = list().await;
    assert_eq!(recovered["session"]["revision_error"], Value::Null);
    assert_eq!(slots(&recovered), [true, false, false]);
    assert_eq!(
        published(),
        (v2(&[("x", true), ("y", false), ("z", false)]), "4\n".into())
    );
    drop(server);

    // Without a generation file the capture keeps its startup sites.
    std::fs::write(&armed, v1(&["x"])).unwrap();
    let fixed = Server::start_with_args(&[
        "--js-invocation-site-store".into(),
        store.display().to_string(),
        "--js-invocation-session-sites".into(),
        armed.display().to_string(),
    ])
    .await;
    std::fs::write(&store, v1(&["y"])).unwrap();
    let kept = serde_json::from_slice::<Value>(
        &assert_contract_response(
            fixed.get("/api/js-invocation-sites").await,
            "get",
            "/api/js-invocation-sites",
            200,
        )
        .await,
    )
    .unwrap();
    assert_eq!(kept["session"]["live"], false);
    assert_eq!(kept["sites"][0]["armed_in_capture"], false);
    assert!(
        kept["next_capture"]
            .as_str()
            .unwrap()
            .starts_with("Tracking starts with the next capture")
    );
    assert_eq!(std::fs::read_to_string(&armed).unwrap(), v1(&["x"]));
}

/// The backend map reads every row through the HAR joins: a response block's
/// headers and remote address name Vercel, Next.js and Cloudflare, cookies
/// match by name, and no credential or whole header value comes back. A
/// second read of the unchanged session answers 304 to its tag.
#[tokio::test]
async fn backend_map_guesses_the_stack_from_headers_without_values() {
    let server = Server::start().await;
    let event = |sequence: u64, request: u64, kind: &str, parent: u64, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
    };
    let target = |text: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[8]) = (2, 128, 2);
        out[4..8].copy_from_slice(&(text.len() as u32).to_le_bytes());
        out[12..12 + text.len()].copy_from_slice(text);
        out
    };
    let block: &[u8] = b"Server: Vercel\r\nX-Vercel-Id: iad1::sfo1::abcde-1732560000000-feedface\r\nX-Powered-By: Next.js\r\nCF-Ray: 8e1b2c3d4e5f6a7b-SJC\r\nSet-Cookie: __cf_bm=BM-SECRET; path=/\r\n";
    // A browser-source response block: status 200 from 104.16.1.1:443.
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5], headers[7]) = (2, 128, 1, 1, 4);
    headers[8..12].copy_from_slice(&5u32.to_le_bytes());
    headers[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    headers[20..22].copy_from_slice(&200u16.to_le_bytes());
    headers[22..24].copy_from_slice(&443u16.to_le_bytes());
    headers[24..28].copy_from_slice(&[104, 16, 1, 1]);
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let mut received = event(4, 17, "response_headers", 1, &headers);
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
    ];
    server.file("events.jsonl", &jsonl(&events));
    let hash = hex::encode(Sha256::digest(block));
    let artifact = json!({"protocol_version":1,"artifact_id":"5","session_id":"1","navigation_id":"0",
        "frame_id":"9","parent_artifact_id":"0","creator_event_id":"4","execution_context_id":"0",
        "capture_origin":"network_request","kind":"response_headers","url":"https://app.example.test/",
        "mime_type":"text/plain","byte_size":block.len(),"sha256":hash,"sensitive":true,
        "content_path":format!("blobs/{hash}.bin")});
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
    server.file(
        "artifacts/manifest.jsonl",
        format!(
            "{artifact}\n{}\n{}\n",
            script_artifact("6", "app.example.test", &script_hash, script),
            script_artifact("7", "elsewhere.test", &other_hash, other)
        )
        .as_bytes(),
    );
    let route = "/api/backend-map";
    let mut answers = 0;
    let (map, tag) = loop {
        let response = server.get(route).await;
        if response.status() != 200 {
            panic!("{}: {}", response.status(), response.text().await.unwrap());
        }
        let tag = response.headers()["etag"].to_str().unwrap().to_owned();
        let bytes = assert_contract_response(response, "get", route, 200).await;
        let map: Value = serde_json::from_slice(&bytes).unwrap();
        if map["coverage"]["complete"] == true && map["coverage"]["rows"] == 2 {
            break (map, tag);
        }
        answers += 1;
        assert!(
            answers < 240,
            "the map never covered the store: {}",
            map["coverage"]
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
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

/// A cookie spans the session: the response that set it, a script write and
/// the request that sent it are all listed with 6,000 records between them,
/// found through the request index, and a write of another name stays out.
#[tokio::test]
async fn cookie_provenance_reads_every_list_and_script_call_of_the_session() {
    let server = Server::start().await;
    let spec = specification();
    let write = |name: &[u8], value: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[8]) = (1, 128, 1, 1);
        out[12..16].copy_from_slice(&(name.len() as u32).to_le_bytes());
        out[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
        out[20..24].copy_from_slice(&((name.len() + value.len() + 1) as u32).to_le_bytes());
        out[72..104].copy_from_slice(&Sha256::digest(value));
        out[104..104 + name.len()].copy_from_slice(name);
        out
    };
    // One included cookie, as protocol/native-network-v3.md lays a list out.
    let list = |sent: bool, name: &[u8], value: &[u8]| {
        let mut out = b"RBCK".to_vec();
        out.extend_from_slice(&[1, 0, if sent { 1 } else { 2 }, 0]);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        let strings: [&[u8]; 6] = [name, value, b".a.test", b"/", b"", b""];
        let mut fixed = [0u8; 64];
        fixed[16..24].copy_from_slice(&1_700_000_000_000i64.to_le_bytes());
        (fixed[24], fixed[25], fixed[26], fixed[27], fixed[28]) = (1, 3, 2, 2, 2);
        fixed[32..36].copy_from_slice(&443i32.to_le_bytes());
        for (index, string) in strings.iter().enumerate() {
            fixed[36 + 4 * index..40 + 4 * index]
                .copy_from_slice(&(string.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(&fixed);
        for string in strings {
            out.extend_from_slice(string);
        }
        out
    };
    let list_record = |sent: bool, bytes: &[u8]| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[5]) = (1, 128, if sent { 1 } else { 2 }, 1);
        out[8..12].copy_from_slice(&1u32.to_le_bytes());
        out[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        out[32..64].copy_from_slice(&Sha256::digest(bytes));
        out
    };
    let artifacts = server.root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let mut events = Vec::new();
    let mut manifest = Vec::new();
    let push = |events: &mut Vec<Value>,
                kind: &str,
                request: u64,
                parent: u64,
                artifact: &str,
                payload: &[u8]| {
        let sequence = events.len() as u64 + 1;
        events.push(json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":artifact,
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false}));
        sequence
    };
    // A request that sets or sends sid=value-1, with its list as artifact `id`.
    let cookie_list = |events: &mut Vec<Value>,
                       manifest: &mut Vec<Value>,
                       request: u64,
                       id: &str,
                       sent: bool| {
        let start = push(events, "request_started", request, 0, "0", b"GET a.test");
        let bytes = list(sent, b"sid", b"value-1");
        let hash = hex::encode(Sha256::digest(&bytes));
        std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), &bytes).unwrap();
        let creator = push(
            events,
            "cookie_list",
            request,
            start,
            id,
            &list_record(sent, &bytes),
        );
        manifest.push(json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"0",
            "frame_id":"9","parent_artifact_id":"0","creator_event_id":creator.to_string(),
            "execution_context_id":"0","capture_origin":"network_request","kind":"cookie_list",
            "url":"https://a.test/","mime_type":"application/x-reb-cookie-list","byte_size":bytes.len(),
            "sha256":hash,"sensitive":true,"content_path":format!("blobs/{hash}.bin")}));
    };
    cookie_list(&mut events, &mut manifest, 1, "1", false);
    push(
        &mut events,
        "script_cookie",
        0,
        0,
        "0",
        &write(b"sid", b"1"),
    );
    push(
        &mut events,
        "script_cookie",
        0,
        0,
        "0",
        &write(b"other", b"2"),
    );
    for request in 2..=6_001u64 {
        push(
            &mut events,
            "request_started",
            request,
            0,
            "0",
            b"GET a.test",
        );
    }
    cookie_list(&mut events, &mut manifest, 6_002, "2", true);
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    server.file("events.jsonl", &jsonl(&events));
    // The request index folds a long store in steps; until it reaches the
    // end an answer says it covered a bounded range, not the store.
    let mut answers = 0;
    let document: Value = loop {
        let document: Value = server
            .get("/api/cookie-provenance?session_id=1&name=sid")
            .await
            .json()
            .await
            .unwrap();
        assert_schema(
            &spec,
            &json!({"$ref": "#/components/schemas/CookieProvenance"}),
            &document,
            "provenance",
        );
        if document["coverage"]["complete"] == true {
            break document;
        }
        assert_eq!(document["coverage"]["scope"], "bounded_range", "{document}");
        answers += 1;
        assert!(
            answers < 240,
            "provenance never covered the store: {document}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    assert_eq!(document["coverage"]["scope"], "store", "{document}");
    assert_eq!(document["coverage"]["complete"], true);
    assert_eq!(document["coverage"]["limited"], false);
    let set_by = document["set_by"].as_array().unwrap();
    assert_eq!(set_by.len(), 1, "{document}");
    assert_eq!(set_by[0]["request_id"], "1");
    assert_eq!(set_by[0]["sequence_number"], "2");
    assert_eq!(
        (&set_by[0]["value_withheld"], &set_by[0]["value_bytes"]),
        (&json!(true), &json!(7))
    );
    let sent_with = document["sent_with"].as_array().unwrap();
    assert_eq!(sent_with.len(), 1, "{document}");
    assert_eq!(sent_with[0]["request_id"], "6002");
    let script = document["script"].as_array().unwrap();
    assert_eq!(script.len(), 1, "{document}");
    assert_eq!(script[0]["api"], "document.cookie set");
    assert_eq!(script[0]["sequence_number"], "3");
    assert_eq!(
        (&document["lists_read"], &document["lists_unread"]),
        (&json!(2), &json!(0))
    );
    assert_eq!(
        document["script_coverage"],
        json!({"complete": true, "located_outside_window": 0, "unreadable": 0})
    );
    assert!(!document.to_string().contains("value-1"));
}
