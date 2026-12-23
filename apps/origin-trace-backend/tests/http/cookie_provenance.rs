//! Cookie provenance reads every cookie list and script call of the session.
use crate::support::{Server, assert_contract_response, assert_schema, jsonl, specification};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
    let read = async || -> Value {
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
        document
    };
    let early = read().await;
    if early["coverage"]["complete"] != true {
        assert_eq!(early["coverage"]["scope"], "bounded_range", "{early}");
    }
    server.wait_for_index().await;
    let document = read().await;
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
    // None of these requests has a recorded end, so no list of theirs is lost.
    assert_eq!(
        document["list_coverage"],
        json!({"complete": true, "requests_without_lists": 0, "requests_in_progress": 0,
            "lists_not_captured": 0, "lists_without_request": 0, "lists_malformed": 0,
            "lists_unreadable": 0})
    );
    assert!(!document.to_string().contains("value-1"));
    // A page of each list, which says the totals and where the next one starts.
    let read = async |page: &str| {
        let path = format!("/api/cookie-provenance?session_id=1&name=sid{page}");
        let response = server.get(&path).await;
        let etag = response.headers()["etag"].to_str().unwrap().to_owned();
        let route = "/api/cookie-provenance";
        let bytes = assert_contract_response(response, "get", route, 200).await;
        (serde_json::from_slice::<Value>(&bytes).unwrap(), etag)
    };
    let (whole, whole_etag) = read("").await;
    assert!(whole.get("page").is_none());
    let (first, etag) = read("&offset=0&limit=1").await;
    let (past, _) = read("&offset=1&limit=1").await;
    for list in ["set_by", "script", "sent_with"] {
        assert_eq!(first[list], whole[list], "{list}");
        assert_eq!(past[list], json!([]), "{list}");
    }
    assert_eq!(
        first["page"],
        json!({"offset": 0, "limit": 1, "next_offset": null,
            "totals": {"set_by": 1, "script": 1, "sent_with": 1}})
    );
    // Another page is another document, so one never answers 304 for it.
    assert_ne!(etag, whole_etag);
}

/// A header block (`source` 1 of the browser, 2 of the network) or a cookie
/// list (`source` 1 sent, 2 received) of a `hop`: state 1 is kept, 3 is empty
/// and 9 is no valid record.
type Part = (&'static str, u8, u8, u32);

/// A redirect from hop 0 to hop 1, of which a store holds `parts`, and
/// whether it holds the end.
fn redirected(parts: &[Part], ended: bool) -> Vec<Value> {
    let mut events = Vec::<Value>::new();
    let mut push = |kind: &str, parent: u64, artifact: &str, payload: &[u8], set: Value| {
        let sequence = events.len() as u64 + 1;
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":artifact,
            "parent_event_id":parent.to_string(),"request_id":"70","process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":13,"initiator_process_id":0,"initiator_request_id":0,
            "browser_context_id_high":"5","browser_context_id_low":"6","loader_kind":3,"scheme_class":2,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false});
        for (key, value) in set.as_object().unwrap() {
            event[key] = value.clone();
        }
        events.push(event);
        sequence
    };
    let mut parent = push("request_started", 0, "0", b"GET a.test", json!({}));
    for hop in 0..=1u32 {
        if hop == 1 {
            let set = json!({"status_code": 302});
            parent = push("request_redirected", parent, "0", b"GET a.test", set);
        }
        for (kind, source, state, _) in parts.iter().filter(|part| part.3 == hop) {
            let mut out = vec![0u8; 128];
            (out[0], out[2], out[4], out[5]) = (1, 128, *source, *state);
            if *kind == "cookie_list" {
                out[20..24].copy_from_slice(&hop.to_le_bytes());
                out[32..64].copy_from_slice(&Sha256::digest(b""));
            } else {
                (out[6], out[8], out[12]) = (u8::from(*source == 1), 1, 20);
                out[16..20].copy_from_slice(&hop.to_le_bytes());
                out[48..80].copy_from_slice(&Sha256::digest(b"block"));
            }
            let artifact = if *state == 1 { "900" } else { "0" };
            push(kind, parent, artifact, &out, json!({"resource_type": 0}));
        }
    }
    if ended {
        let set = json!({"status_code": 200});
        let head = push("response_started", parent, "0", b"text/plain", set.clone());
        push("request_completed", head, "0", b"completed", set);
    }
    events
}

/// A list the capture lost without a gap record: the request's cookies, its
/// row and the cookie's provenance all say so, for none may read as proof
/// that no response set the cookie.
#[tokio::test]
async fn a_lost_cookie_list_is_said_by_the_request_its_row_and_the_provenance() {
    const ASKED: [Part; 2] = [("request_headers", 1, 1, 0), ("request_headers", 1, 1, 1)];
    const BLOCK: Part = ("request_headers", 2, 1, 0);
    const SENT: Part = ("cookie_list", 1, 3, 0);
    const RECEIVED: Part = ("cookie_list", 2, 3, 0);
    let next = |part: Part| (part.0, part.1, part.2, 1);
    let last = [next(BLOCK), next(SENT), next(RECEIVED)];
    let first = [BLOCK, SENT, RECEIVED];
    let missing = |sent: Value, received: Value| json!([sent, received]);
    let null = Value::Null;
    let cases = [
        // Everything arrived.
        (
            [&first[..], &last].concat(),
            true,
            null.clone(),
            0,
            "complete",
        ),
        // The list of what the redirect set.
        (
            [&[BLOCK, SENT][..], &last].concat(),
            true,
            json!([{"part": "received_cookies", "reason": "no_record"}]),
            0,
            "requests_without_lists",
        ),
        // The list the last hop sent, beside its headers.
        (
            [&first[..], &[next(BLOCK), next(RECEIVED)]].concat(),
            true,
            json!([{"part": "sent_cookies", "reason": "no_record"}]),
            1,
            "requests_without_lists",
        ),
        // A list that is no valid record.
        (
            [&[BLOCK, SENT, ("cookie_list", 2, 9, 0)][..], &last].concat(),
            true,
            json!([{"part": "received_cookies", "reason": "no_record"}]),
            0,
            "lists_malformed",
        ),
        // The request never ended, so its last hop's lists may still come.
        (
            first.to_vec(),
            false,
            null.clone(),
            1,
            "requests_in_progress",
        ),
    ];
    let reasons = [
        missing(null.clone(), null.clone()),
        missing(null.clone(), json!("no_raw_response")),
        missing(json!("not_reported"), null.clone()),
        missing(null.clone(), json!("no_raw_response")),
        missing(json!("in_progress"), null.clone()),
    ];
    for ((parts, ended, lost, hop, count), reason) in cases.into_iter().zip(reasons) {
        let server = Server::start().await;
        let parts = [&ASKED[..], &parts].concat();
        server.file("events.jsonl", &jsonl(&redirected(&parts, ended)));
        server.file("artifacts/manifest.jsonl", b"");
        server.wait_for_index().await;
        let read = async |path: &str, query: &str| -> Value {
            let response = server.get(&format!("{path}?{query}")).await;
            let bytes = assert_contract_response(response, "get", path, 200).await;
            serde_json::from_slice(&bytes).unwrap()
        };
        let rows = read("/api/requests", "wait_ms=20000").await;
        let lost = if lost.is_null() { json!([]) } else { lost };
        assert_eq!(rows["requests"][0]["headers_lost"], lost, "{count}");
        let cookies = read("/api/request-cookies", "session_id=1&request_id=70").await;
        let hop = &cookies["hops"][hop];
        assert_eq!(
            json!([hop["sent_missing"], hop["received_missing"]]),
            reason,
            "{count}: {cookies}"
        );
        let provenance = read("/api/cookie-provenance", "session_id=1&name=sid").await;
        let coverage = &provenance["list_coverage"];
        assert_eq!(coverage["complete"], count == "complete", "{coverage}");
        if count != "complete" {
            assert_eq!(coverage[count], 1, "{coverage}");
        }
    }
}
