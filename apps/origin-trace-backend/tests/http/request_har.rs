//! The bodies of the request HAR export: every retained body is in it, in each
//! payload version, and everything it lacks is named by entry and in the log.
use crate::support::{STALL, Server, assert_contract_response, jsonl};
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const ROUTE: &str = "/api/requests/har";

/// A store built record by record: sequence numbers count up from 1.
#[derive(Default)]
pub(crate) struct Store {
    events: Vec<Value>,
    pub(crate) manifest: Vec<Value>,
    blobs: Vec<(String, Vec<u8>)>,
}
impl Store {
    /// Appends a record of browser process 7 and returns its sequence number.
    pub(crate) fn event(
        &mut self,
        request: u64,
        kind: &str,
        parent: u64,
        payload: &[u8],
        set: Value,
    ) -> u64 {
        let sequence = self.events.len() as u64 + 1;
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * sequence).to_string(),"navigation_id":"0","frame_id":"9","artifact_id":"0",
            "parent_event_id":parent.to_string(),"request_id":request.to_string(),"process_id":7,"thread_id":1,"tab_id":1,
            "category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,"encoded_data_length":"0",
            "decoded_body_length":"0","resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false});
        for (key, value) in set.as_object().unwrap() {
            event[key] = value.clone();
        }
        self.events.push(event);
        sequence
    }
    /// Retains `bytes` as an artifact the next record, or `creator`, created.
    pub(crate) fn artifact(
        &mut self,
        kind: &str,
        origin: &str,
        creator: u64,
        bytes: &[u8],
    ) -> String {
        let id = (self.manifest.len() + 100).to_string();
        let hash = hex::encode(Sha256::digest(bytes));
        self.manifest.push(json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"0",
            "frame_id":"9","parent_artifact_id":"0","creator_event_id":creator.to_string(),"execution_context_id":"0",
            "capture_origin":origin,"kind":kind,"url":"https://example.test/body","mime_type":"text/plain",
            "byte_size":bytes.len(),"sha256":hash,"sensitive":kind != "javascript" && kind != "wasm",
            "content_path":format!("blobs/{hash}.bin")}));
        self.blobs.push((hash, bytes.to_vec()));
        id
    }
    pub(crate) fn next(&self) -> u64 {
        self.events.len() as u64 + 1
    }
    fn start(&mut self, request: u64, method: &str, resource: u64) -> u64 {
        let payload = format!("{method} example.test");
        let set = json!({"resource_type": resource});
        self.event(request, "request_started", 0, payload.as_bytes(), set)
    }
    /// A request_body record of payload `version`, with its artifact when it
    /// has bytes and the state says they were captured.
    fn body(&mut self, request: u64, start: u64, version: u8, state: u8, bytes: &[u8]) {
        let mut out = vec![0u8; 128];
        // Kind 1 is bytes in memory, kind 2 a file; bit 0 is content capture,
        // bit 1 a digest, bit 3 a length of the in-memory parts only.
        (out[0], out[2], out[4], out[5]) = (version, 128, 1, state);
        (out[6], out[24]) = (1, 1);
        let mut set = json!({});
        if state == 4 {
            (out[6], out[7]) = (0x13 | if version == 2 { 0x40 } else { 0 }, 10);
            out[8..16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            out[16..24].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            out[32..64].copy_from_slice(&Sha256::digest(bytes));
            out[64..74].copy_from_slice(b"text/plain");
            let creator = self.next();
            let id = self.artifact("request_body", "network_request", creator, bytes);
            set = json!({"artifact_id": id});
        } else if state == 1 {
            (out[4], out[24]) = (0, 0);
        } else {
            (out[4], out[6]) = (2, 9);
        }
        self.event(request, "request_body", start, &out, set);
    }
    /// The final response with its body record, and the request's end.
    fn finish(&mut self, request: u64, start: u64, payload: &[u8], state: u8, bytes: &[u8]) -> u64 {
        let set = json!({"status_code": 200});
        let response = self.event(request, "response_started", start, payload, set);
        if state != 0 {
            let mut out = vec![0u8; 128];
            (out[0], out[2], out[4]) = (3, 128, state);
            out[8..16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            out[16..24].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            let mut set = json!({});
            if !bytes.is_empty() {
                out[32..64].copy_from_slice(&Sha256::digest(bytes));
                let creator = self.next();
                let id = self.artifact("response_body", "network_request", creator, bytes);
                self.manifest.last_mut().unwrap()["capture_origin"] = json!("network_response");
                self.manifest.last_mut().unwrap()["creator_event_id"] = json!(response.to_string());
                set = json!({"artifact_id": id});
            }
            self.event(request, "response_body", response, &out, set);
        }
        if state == 5 {
            // Cancelled: the end says nothing of what had arrived.
            let set = json!({"error_code": -3});
            self.event(request, "request_failed", response, b"", set);
        } else {
            let set = json!({"decoded_body_length": bytes.len().max(9).to_string()});
            self.event(request, "request_completed", response, b"", set);
        }
        response
    }
    pub(crate) fn write(&self, server: &Server) {
        server.file("events.jsonl", &jsonl(&self.events));
        server.file("artifacts/manifest.jsonl", &jsonl(&self.manifest));
        for (hash, bytes) in &self.blobs {
            server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
        }
    }
}

/// The archive of `query` once the index covers the store.
pub(crate) async fn archive(server: &Server, query: &str) -> Value {
    for _ in 0..240 {
        let response = server.get(&format!("{ROUTE}?{query}")).await;
        let bytes = assert_contract_response(response, "get", ROUTE, 200).await;
        let har: Value = serde_json::from_slice(&bytes).unwrap();
        if har["log"]["_reb"]["index"]["complete"] == true {
            return har["log"].clone();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("the export never covered the store");
}

pub(crate) fn entries(log: &Value, request: u64) -> Vec<&Value> {
    let id = Value::from(request.to_string());
    log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["_reb"]["request_id"] == id)
        .collect()
}

/// The reasons an entry gives for `part`.
pub(crate) fn reasons<'a>(entry: &'a Value, part: &str) -> Vec<&'a str> {
    entry["_reb"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|gap| gap["part"] == part)
        .map(|gap| gap["reason"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn request_har_carries_every_retained_body_and_names_the_rest() {
    let mut store = Store::default();
    let json_body = "{\"note\":\"it's \\\"quoted\\\"\",\n\"n\":1}\0";
    let binary = [0xffu8, 0, 1, b'\n'];
    // 20: a version 2 record, answered by a script kept as a source artifact.
    let start = store.start(20, "POST", 3);
    store.body(20, start, 2, 4, json_body.as_bytes());
    let response = store.finish(20, start, b"text/javascript", 0, b"");
    let script = "export const é = 1;";
    let script_id = store.artifact(
        "javascript",
        "network_response",
        response,
        script.as_bytes(),
    );
    // Another response's script is never this one's body.
    store.artifact("javascript", "network_response", response + 900, b"other");
    // 21: a version 1 record of bytes that are not text, answered by a module.
    let start = store.start(21, "POST", 0);
    store.body(21, start, 1, 4, &binary);
    let response = store.finish(21, start, b"application/wasm", 0, b"");
    let module = b"\0asm\x01\0\0\0\xff";
    store.artifact("wasm", "network_response", response, module);
    // 22: a file the capture did not read. 23: a version no reader knows.
    let start = store.start(22, "POST", 0);
    store.body(22, start, 2, 6, b"");
    store.finish(22, start, b"text/plain", 1, b"answer");
    let start = store.start(23, "POST", 0);
    store.body(23, start, 3, 4, b"future");
    store.finish(23, start, b"text/plain", 1, b"answer");
    // 24: a stream the page cancelled after some of it arrived.
    let start = store.start(24, "GET", 0);
    store.body(24, start, 2, 1, b"");
    store.finish(24, start, b"text/event-stream", 5, b"data: 1\n\n");
    // 25: both bodies were altered in the store after they were captured.
    let start = store.start(25, "POST", 0);
    store.body(25, start, 2, 4, b"altered request");
    let altered_request = store.blobs.last().unwrap().0.clone();
    store.finish(25, start, b"text/plain", 1, b"altered answer");
    let altered_response = store.blobs.last().unwrap().0.clone();
    // 26: a 307 sends the body again, a 303 drops it.
    let start = store.start(26, "POST", 0);
    store.body(26, start, 2, 4, b"sent twice");
    let set = json!({"status_code": 307});
    let again = store.event(26, "request_redirected", start, b"POST example.test", set);
    let set = json!({"status_code": 303});
    let dropped = store.event(26, "request_redirected", again, b"GET example.test", set);
    store.finish(26, dropped, b"text/plain", 1, b"answer");
    // 27: a body nothing recorded. 28: a script that was not retained.
    let start = store.start(27, "POST", 0);
    store.finish(27, start, b"text/plain", 1, b"answer");
    let start = store.start(28, "GET", 3);
    store.body(28, start, 2, 1, b"");
    store.finish(28, start, b"text/javascript", 0, b"");

    let server = Server::start().await;
    store.write(&server);
    for (hash, bytes) in [
        (altered_request, b"ALTERED request".as_slice()),
        (altered_response, b"ALTERED answer"),
    ] {
        server.file(&format!("artifacts/blobs/{hash}.bin"), bytes);
    }
    let log = archive(&server, "").await;

    let entry = entries(&log, 20)[0];
    assert_eq!(entry["request"]["postData"]["text"], json_body);
    assert_eq!(entry["request"]["bodySize"], json_body.len());
    assert_eq!(entry["_reb"]["request_body"], "captured");
    assert_eq!(entry["response"]["content"]["text"], script);
    assert_eq!(entry["response"]["content"]["size"], script.len());
    assert_eq!(entry["_reb"]["response_body"], "source_artifact");
    assert_eq!(entry["_reb"]["response_body_artifact_id"], script_id);
    assert!(reasons(entry, "request_body").is_empty(), "{entry}");
    assert!(reasons(entry, "response_body").is_empty(), "{entry}");

    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let entry = entries(&log, 21)[0];
    assert_eq!(entry["request"]["postData"]["_reb_base64"], encode(&binary));
    let content = &entry["response"]["content"];
    assert_eq!(content["text"], encode(module));
    assert_eq!(content["encoding"], "base64");
    assert_eq!(content["size"], module.len());

    let entry = entries(&log, 22)[0];
    assert_eq!(entry["_reb"]["request_body"], "not_captured_body_kind");
    assert_eq!(entry["request"]["bodySize"], -1, "its length is not known");
    assert_eq!(entry["request"]["postData"]["text"], "");
    assert_eq!(
        reasons(entry, "request_body"),
        ["not_captured_body_kind"],
        "{entry}"
    );
    let entry = entries(&log, 23)[0];
    assert_eq!(entry["_reb"]["request_body"], "malformed");
    assert_eq!(reasons(entry, "request_body"), ["malformed"]);

    let entry = entries(&log, 24)[0];
    assert_eq!(entry["_reb"]["request_body"], "no_body");
    assert_eq!(entry["request"]["bodySize"], 0);
    assert!(entry["request"].get("postData").is_none());
    let content = &entry["response"]["content"];
    assert_eq!(content["text"], "data: 1\n\n");
    assert_eq!(content["size"], 9);
    assert!(content["comment"].as_str().unwrap().contains("cancelled"));
    assert_eq!(reasons(entry, "response_body"), ["cancelled"]);

    let entry = entries(&log, 25)[0];
    assert_eq!(entry["request"]["postData"]["text"], "");
    assert!(entry["response"]["content"].get("text").is_none());
    for part in ["request_body", "response_body"] {
        assert_eq!(reasons(entry, part), ["artifact_mismatch"], "{entry}");
    }
    assert!(!log.to_string().contains("ALTERED"));

    let hops = entries(&log, 26);
    assert_eq!(hops.len(), 3);
    for (hop, own) in [(hops[0], Value::Null), (hops[1], json!(0))] {
        assert_eq!(hop["request"]["method"], "POST");
        assert_eq!(hop["request"]["postData"]["text"], "sent twice");
        assert_eq!(hop["_reb"]["request_body_hop"], own);
        assert_eq!(hop["_reb"]["response_body"], "redirected");
    }
    assert_eq!(hops[2]["request"]["method"], "GET");
    assert_eq!(hops[2]["_reb"]["request_body"], "no_body");
    assert!(hops[2]["request"].get("postData").is_none());

    let entry = entries(&log, 27)[0];
    assert_eq!(entry["_reb"]["request_body"], "no_record");
    assert_eq!(reasons(entry, "request_body"), ["no_record"]);
    let entry = entries(&log, 28)[0];
    assert_eq!(reasons(entry, "response_body"), ["source_artifact_missing"]);
    assert!(entry["response"]["content"]["comment"].is_string());

    // Pages of rows that miss parts are not complete either, and still hold
    // every row between them.
    let (mut paged, mut next) = (Vec::new(), Some(0));
    while let Some(offset) = next {
        let page = archive(&server, &format!("offset={offset}&limit=3")).await;
        paged.extend(page["entries"].as_array().unwrap().clone());
        next = page["_reb"]["page"]["next_offset"].as_u64();
    }
    assert_eq!(&json!(paged), &log["entries"]);

    // The log counts each part and reason, and is not complete.
    let summary = &log["_reb"];
    assert_eq!(summary["complete"], false);
    assert_eq!(summary["error"], Value::Null);
    let counted = |part: &str, reason: &str| {
        summary["missing"]
            .as_array()
            .unwrap()
            .iter()
            .find(|gap| gap["part"] == part && gap["reason"] == reason)
            .map(|gap| gap["entries"].clone())
    };
    assert_eq!(counted("request_body", "artifact_mismatch"), Some(json!(1)));
    assert_eq!(counted("request_body", "no_record"), Some(json!(1)));
    assert_eq!(counted("response_body", "cancelled"), Some(json!(1)));
    // No request of this store has a header block or a whole URL.
    assert_eq!(summary["incomplete_entries"], summary["entries"]);
    assert_eq!(
        counted("url", "host_only"),
        Some(summary["entries"].clone())
    );
}

/// A request with all its records leaves nothing to name; one altered header
/// block, or a credential value not asked for, does.
#[tokio::test]
async fn request_har_is_complete_only_when_nothing_is_missing() {
    let mut store = Store::default();
    let start = store.start(30, "POST", 0);
    let mut target = vec![0u8; 128];
    (target[0], target[2], target[4], target[8]) = (2, 128, 5, 2);
    target[12..17].copy_from_slice(b"/send");
    store.event(30, "request_target", start, &target, json!({}));
    store.body(30, start, 2, 4, b"a=1&b=2");
    let block = b"Accept: */*\r\nAuthorization: Bearer har-SECRET\r\n";
    let creator = store.next();
    let header_id = store.artifact("request_headers", "network_request", creator, block);
    let header_hash = store.blobs.last().unwrap().0.clone();
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5]) = (2, 128, 2, 1);
    headers[8] = 2;
    headers[12] = block.len() as u8;
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let set = json!({"artifact_id": header_id});
    store.event(30, "request_headers", start, &headers, set);
    let response = store.finish(30, start, b"text/plain", 1, b"answer");
    // The response had no headers at all, which is nothing missing.
    let mut empty = vec![0u8; 128];
    (empty[0], empty[2], empty[4], empty[5]) = (2, 128, 2, 3);
    empty[20..22].copy_from_slice(&200u16.to_le_bytes());
    empty[48..80].copy_from_slice(&Sha256::digest(b""));
    store.event(30, "response_headers", response, &empty, json!({}));

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "credential_values=1").await;
    assert_eq!(log["_reb"]["complete"], true, "{log}");
    assert_eq!(log["_reb"]["missing"], json!([]));
    assert_eq!(log["_reb"]["incomplete_entries"], 0);
    assert_eq!(log["entries"][0]["_reb"]["missing"], json!([]));
    assert_eq!(
        log["entries"][0]["request"]["url"],
        "https://example.test/send"
    );

    let log = archive(&server, "").await;
    assert_eq!(log["_reb"]["complete"], false);
    assert_eq!(
        log["_reb"]["missing"],
        json!([{"part": "request_headers", "reason": "credential_values_withheld", "entries": 1}])
    );

    let altered = [b"X".as_slice(), &block[1..]].concat();
    server.file(&format!("artifacts/blobs/{header_hash}.bin"), &altered);
    let log = archive(&server, "credential_values=1").await;
    assert_eq!(log["_reb"]["complete"], false);
    assert_eq!(
        log["entries"][0]["_reb"]["missing"],
        json!([{"part": "request_headers", "reason": "artifact_mismatch", "artifact_id": header_id}])
    );
    assert_eq!(log["entries"][0]["request"]["headers"], json!([]));

    // A line of the store that cannot be read may have been a request.
    server.file(&format!("artifacts/blobs/{header_hash}.bin"), block);
    let events = server.root.path().join("events.jsonl");
    let mut events = std::fs::File::options().append(true).open(events).unwrap();
    std::io::Write::write_all(&mut events, b"not a record\n").unwrap();
    let log = archive(&server, "credential_values=1").await;
    assert_eq!(log["_reb"]["missing"], json!([]));
    assert_eq!(log["_reb"]["index"]["malformed_records"], "1");
    assert_eq!(log["_reb"]["complete"], false);
}

/// A row the browser process never saw, such as an answer from a service
/// worker, keeps its whole URL and a duration its timings add up to.
#[tokio::test]
async fn an_unlinked_har_entry_adds_up_and_names_what_it_lacks() {
    let mut store = Store::default();
    let renderer = |set: Value| {
        let mut value = json!({"process_id": 9});
        for (key, field) in set.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    };
    let set = renderer(json!({}));
    let start = store.event(40, "request_initiated", 0, b"POST example.test", set);
    let long = format!("/{}?end=1", "p".repeat(200));
    let creator = store.next();
    let id = store.artifact(
        "request_target",
        "network_request",
        creator,
        long.as_bytes(),
    );
    let mut target = vec![0u8; 128];
    (target[0], target[2], target[8], target[9]) = (2, 128, 2, 1);
    target[4..8].copy_from_slice(&(long.len() as u32).to_le_bytes());
    target[12..].copy_from_slice(&long.as_bytes()[..116]);
    let set = renderer(json!({"artifact_id": id}));
    store.event(40, "request_target", start, &target, set);
    // Flag bit 2: a service worker answered it in the renderer.
    let set = renderer(json!({"status_code": 200, "flags": 4}));
    store.event(40, "request_completed", start, b"completed", set);

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "").await;
    let entry = &log["entries"][0];
    assert_eq!(entry["_reb"]["outcome"], "unlinked", "{entry}");
    assert_eq!(
        entry["request"]["url"],
        format!("https://example.test{long}")
    );
    assert_eq!(entry["_reb"]["url_complete"], true);
    assert_eq!(entry["time"], 2.0);
    let timings = &entry["timings"];
    let sum: f64 = ["send", "wait", "receive"]
        .iter()
        .map(|key| timings[key].as_f64().unwrap())
        .sum();
    assert_eq!(sum, 2.0, "HAR 1.2: time is the sum of the timings");
    assert_eq!(reasons(entry, "request_body"), ["no_record"]);
    assert_eq!(reasons(entry, "request_headers"), ["no_record"]);
    assert_eq!(reasons(entry, "response_body").len(), 1);
    assert_eq!(log["_reb"]["complete"], false);
}

/// A request Blink refused was never on the wire, so an entry of one that would
/// have sent no body misses nothing.
#[tokio::test]
async fn a_refused_request_leaves_the_archive_complete() {
    let mut store = Store::default();
    let page = json!({"process_id": 9});
    let start = store.event(
        41,
        "request_initiated",
        0,
        b"GET example.test",
        page.clone(),
    );
    let mut target = vec![0u8; 128];
    (target[0], target[2], target[8]) = (2, 128, 2);
    target[4..8].copy_from_slice(&5u32.to_le_bytes());
    target[12..17].copy_from_slice(b"/sent");
    store.event(41, "request_target", start, &target, page);
    let failed = json!({"process_id": 9, "error_code": -30});
    store.event(
        41,
        "request_failed",
        start,
        b"blocked_before_network; csp",
        failed,
    );

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "").await;
    let entry = &log["entries"][0];
    assert_eq!(entry["request"]["url"], "https://example.test/sent");
    assert_eq!(entry["response"]["status"], 0);
    assert_eq!(entry["_reb"]["blocked_reason"], "csp", "{entry}");
    assert_eq!(entry["_reb"]["missing"], json!([]));
    assert_eq!(log["_reb"]["complete"], true, "{}", log["_reb"]);
}

/// What a service worker answered is under a request ID of its own, and is the
/// response of the entry all the same: also of one a network attempt raced.
#[tokio::test]
async fn a_service_workers_answer_is_the_response_of_its_har_entry() {
    let mut store = Store::default();
    let page = |set: Value| {
        let mut value = json!({"process_id": 9, "flags": 4});
        for (key, field) in set.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    };
    let answer = |store: &mut Store, asked: u64, number: u64, state: u8, block: &[u8]| {
        let id = (1 << 52) + (1 << 51) + number;
        // Every record of the answer names the request it is for.
        let link = |field: &str, value: Value| {
            let mut link = json!({"initiator_process_id": 9, "initiator_request_id": asked});
            link[field] = value;
            link
        };
        let mut head = link("status_code", json!(200));
        head["flags"] = json!(4);
        let response = store.event(id, "response_started", 0, b"text/plain", head);
        let mut headers = vec![0u8; 128];
        (headers[0], headers[2], headers[4], headers[5]) = (2, 128, 1, state);
        headers[8] = 2;
        headers[12] = block.len() as u8;
        headers[20..22].copy_from_slice(&200u16.to_le_bytes());
        headers[48..80].copy_from_slice(&Sha256::digest(block));
        let creator = store.next();
        let artifact = store.artifact("response_headers", "network_request", creator, block);
        let kept = if state == 1 { &artifact } else { "0" };
        let set = link("artifact_id", json!(kept));
        store.event(id, "response_headers", response, &headers, set);
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[8], out[16]) = (3, 128, 1, 4, 4);
        out[32..64].copy_from_slice(&Sha256::digest(b"made"));
        let creator = store.next();
        let artifact = store.artifact("response_body", "network_response", creator, b"made");
        store.manifest.last_mut().unwrap()["creator_event_id"] = json!(response.to_string());
        let set = link("artifact_id", json!(artifact));
        store.event(id, "response_body", response, &out, set);
    };
    let block = b"Content-Type: text/plain\r\nX-Made-By: worker\r\n";
    let set = page(json!({"flags": 0}));
    let start = store.event(41, "request_initiated", 0, b"GET example.test", set);
    answer(&mut store, 41, 1, 1, block);
    let set = page(json!({"status_code": 200, "decoded_body_length": "4"}));
    store.event(41, "request_completed", start, b"completed", set.clone());
    // 42: the block was not kept. 43: the network was asked as well.
    let start = store.event(
        42,
        "request_initiated",
        0,
        b"GET example.test",
        page(json!({})),
    );
    answer(&mut store, 42, 2, 5, block);
    store.event(42, "request_completed", start, b"completed", set.clone());
    let start = store.event(
        43,
        "request_initiated",
        0,
        b"GET example.test",
        page(json!({})),
    );
    let sent = store.start(60, "GET", 13);
    answer(&mut store, 43, 3, 1, block);
    store.finish(60, sent, b"text/html", 1, b"from the network");
    let raced = store.events.iter_mut();
    for event in raced.filter(|event| event["request_id"] == "60") {
        event["initiator_process_id"] = json!(9);
        event["initiator_request_id"] = json!(43);
    }
    store.event(43, "request_completed", start, b"completed", set);

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "credential_values=1").await;
    let entries = log["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "{log}");
    let made = json!([{"name": "Content-Type", "value": "text/plain"},
        {"name": "X-Made-By", "value": "worker"}]);
    for (entry, headers, missing) in [
        (&entries[0], &made, vec![]),
        (
            &entries[1],
            &json!([]),
            vec!["not_captured_artifact_unavailable"],
        ),
        (&entries[2], &made, vec![]),
    ] {
        let response = &entry["response"];
        assert_eq!(&response["headers"], headers, "{entry}");
        assert_eq!(response["content"]["text"], "made", "{entry}");
        assert_eq!(response["content"]["mimeType"], "text/plain", "{entry}");
        assert_eq!(reasons(entry, "response_headers"), missing, "{entry}");
    }
}

/// A redirect a service worker answered with and the page did not follow is the
/// entry's response, and its `location` header the only record of where it went.
#[tokio::test]
async fn a_redirect_of_a_service_worker_names_where_it_went() {
    let mut store = Store::default();
    let page = |extra: Value| {
        let mut value = json!({"process_id": 9});
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    };
    let start = store.event(
        44,
        "request_initiated",
        0,
        b"GET example.test",
        page(json!({})),
    );
    let mut target = vec![0u8; 128];
    (target[0], target[2], target[8]) = (2, 128, 2);
    target[4..8].copy_from_slice(&5u32.to_le_bytes());
    target[12..17].copy_from_slice(b"/sent");
    store.event(44, "request_target", start, &target, page(json!({})));
    let id = (1 << 52) + (1 << 51) + 4;
    let link = |extra: Value| {
        let mut link = json!({"initiator_process_id": 9, "initiator_request_id": 44});
        for (key, field) in extra.as_object().unwrap() {
            link[key] = field.clone();
        }
        link
    };
    let head = link(json!({"status_code": 302, "flags": 4}));
    let response = store.event(id, "response_started", 0, b"", head);
    let block = b"Location: /to?a=1\r\n";
    let mut headers = vec![0u8; 128];
    (headers[0], headers[2], headers[4], headers[5]) = (2, 128, 1, 1);
    headers[8] = 1;
    headers[12] = block.len() as u8;
    headers[20..22].copy_from_slice(&302u16.to_le_bytes());
    headers[48..80].copy_from_slice(&Sha256::digest(block));
    let creator = store.next();
    let artifact = store.artifact("response_headers", "network_request", creator, block);
    let set = link(json!({"artifact_id": artifact}));
    store.event(id, "response_headers", response, &headers, set);
    let mut out = vec![0u8; 128];
    (out[0], out[2], out[4]) = (3, 128, 8);
    store.event(id, "response_body", response, &out, link(json!({})));
    let set = json!({"status_code": 302, "flags": 4, "error_code": -3});
    let ended = b"failed; redirect_not_followed";
    store.event(44, "request_failed", start, ended, page(set));

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "").await;
    let entry = &log["entries"][0];
    assert_eq!(entry["request"]["url"], "https://example.test/sent");
    let response = &entry["response"];
    assert_eq!(response["status"], 302, "{entry}");
    assert_eq!(response["redirectURL"], "https://example.test/to?a=1");
    assert_eq!(entry["_reb"]["redirect_not_followed"], true);
    assert_eq!(entry["_reb"]["response_body"], "redirected");
    assert_eq!(entry["_reb"]["from_service_worker"], true);
    assert_eq!(reasons(entry, "response_body"), Vec::<String>::new());
    assert_eq!(log["entries"].as_array().unwrap().len(), 1);
}

/// The memory of the backend in megabytes.
fn resident(server: &Server) -> u64 {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &server.child.id().to_string()])
        .output()
        .unwrap();
    let kilobytes = String::from_utf8(output.stdout).unwrap();
    kilobytes.trim().parse::<u64>().unwrap() / 1024
}

/// Two exports at once, each in the middle of a body of 64 MB, hold a piece of
/// it. Each held several copies of the body before.
#[tokio::test]
async fn an_export_holds_a_piece_of_a_body_however_large_it_is() {
    const BODY: usize = 64_000_000;
    let server = Server::start().await;
    let mut store = Store::default();
    let start = store.start(1, "GET", 13);
    store.finish(1, start, b"text/plain", 1, &vec![b'a'; BODY]);
    store.write(&server);
    drop(store);
    server.wait_for_index().await;
    let before = resident(&server);
    let mut exports = [server.get(ROUTE).await, server.get(ROUTE).await];
    let mut read = [0, 0];
    for (export, read) in exports.iter_mut().zip(&mut read) {
        while *read < BODY / 2 {
            *read += export.chunk().await.unwrap().unwrap().len();
        }
    }
    // Neither can go on before its client reads the rest.
    let held = resident(&server).saturating_sub(before);
    assert!(held < 32, "two exports of a 64 MB body hold {held} MB");
    for (export, read) in exports.iter_mut().zip(&mut read) {
        while let Some(chunk) = export.chunk().await.unwrap() {
            *read += chunk.len();
        }
        assert!(*read > BODY);
    }
}

/// Two exports run at once. A client that stops reading one gives its place up,
/// so later exports and backend maps run, and gets the rest when it reads on.
#[tokio::test]
async fn exports_whose_clients_stop_reading_leave_their_places_to_others() {
    let mut store = Store::default();
    // Several times what the sockets hold.
    let answer = "a line of an answer\n".repeat(1_500_000);
    let start = store.start(20, "GET", 0);
    store.finish(20, start, b"text/plain", 1, answer.as_bytes());
    let server = Server::start().await;
    store.write(&server);
    server.wait_for_index().await;
    let mut stopped = Vec::new();
    for _ in 0..2 {
        let export = server.get(ROUTE).await;
        assert_eq!(export.status(), 200);
        stopped.push(export);
    }
    let ask = async |other: &str| {
        let waiting = Instant::now();
        loop {
            let response = server.get(other).await;
            if response.status() == 200 {
                return response.bytes().await.unwrap();
            }
            assert_eq!(response.status(), 429, "{other}");
            assert!(waiting.elapsed() < STALL, "{other} never got a place");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    ask("/api/backend-map").await;
    let whole = ask(ROUTE).await;
    assert!(whole.len() > answer.len());
    for export in stopped {
        assert!(export.bytes().await.unwrap() == whole);
    }
}

/// HAR readers drop or misread an entry whose `httpVersion` they do not know:
/// it holds one in the form HAR 1.2 shows, and `_reb.protocol` only what was
/// captured. Empty is what browsers write when nothing says the version.
#[tokio::test]
async fn an_entry_names_an_http_version_a_har_reader_knows() {
    let mut store = Store::default();
    // Byte 8 is the scheme: 1 is http, 2 https.
    let target = |scheme: u8| {
        let mut out = vec![0u8; 128];
        (out[0], out[2], out[4], out[8], out[12]) = (2, 128, 1, scheme, b'/');
        out
    };
    let mut answered = |request: u64, scheme: u8, mime: &[u8]| {
        let start = store.start(request, "GET", 0);
        store.event(request, "request_target", start, &target(scheme), json!({}));
        store.finish(request, start, mime, 0, b"");
    };
    answered(17, 2, b"text/html; protocol=h2");
    answered(18, 2, b"text/html; protocol=h3");
    answered(19, 1, b"text/html; protocol=http/1.1");
    // Chromium writes `unknown` where nothing was negotiated.
    answered(20, 1, b"text/html; protocol=unknown");
    answered(21, 2, b"text/html; protocol=unknown");
    for (request, scheme) in [(22, 1), (23, 2)] {
        let start = store.start(request, "GET", 0);
        store.event(request, "request_target", start, &target(scheme), json!({}));
        let set = json!({"error_code": -102});
        store.event(request, "request_failed", start, b"", set);
    }
    // A redirect's record has no protocol: https may have spoken any.
    let start = store.start(24, "GET", 0);
    store.event(24, "request_target", start, &target(2), json!({}));
    let set = json!({"status_code": 302});
    let hop = store.event(24, "request_redirected", start, b"GET example.test", set);
    store.event(24, "request_target", hop, &target(2), json!({}));
    store.finish(24, hop, b"text/html; protocol=h2", 0, b"");

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "").await;
    let named = |request: u64| -> Vec<(Value, Value, Value)> {
        entries(&log, request)
            .iter()
            .map(|entry| {
                let version = |side: &str| entry[side]["httpVersion"].clone();
                let protocol = entry["_reb"]["protocol"].clone();
                (version("request"), version("response"), protocol)
            })
            .collect()
    };
    let same = |version: &str, protocol: Value| (json!(version), json!(version), protocol);
    assert_eq!(named(17), [same("HTTP/2", json!("h2"))]);
    assert_eq!(named(18), [same("HTTP/3", json!("h3"))]);
    assert_eq!(named(19), [same("HTTP/1.1", json!("http/1.1"))]);
    assert_eq!(named(20), [same("HTTP/1.1", Value::Null)]);
    assert_eq!(named(21), [same("HTTP/1.1", Value::Null)]);
    assert_eq!(named(22), [same("HTTP/1.1", Value::Null)]);
    assert_eq!(named(23), [same("", Value::Null)]);
    let redirected = [same("", Value::Null), same("HTTP/2", json!("h2"))];
    assert_eq!(named(24), redirected);
}

/// A request that never reached the network, and every request of a session
/// without request content, had a bare host as its URL, and a strict HAR reader
/// refused the whole archive over it. An entry has an absolute URL of what was
/// recorded, and its comment says what was not.
#[tokio::test]
async fn every_entry_has_an_absolute_url_that_claims_no_more_than_was_recorded() {
    let server = Server::start().await;
    let mut store = Store::default();
    // Recorded with its scheme, which every current session does.
    let http = store.event(
        1,
        "request_started",
        0,
        b"GET one.test",
        json!({"scheme_class": 1}),
    );
    // A redirect's record has no scheme.
    let hop = store.event(
        1,
        "request_redirected",
        http,
        b"GET two.test",
        json!({"status_code": 302}),
    );
    store.finish(1, hop, b"text/plain", 0, b"");
    // Before scheme classes.
    let plain = store.start(2, "GET", 0);
    store.finish(2, plain, b"text/plain", 0, b"");
    // A renderer's request that never reached the network.
    let renderer = json!({"process_id": 9, "scheme_class": 2, "loader_kind": 16});
    store.event(3, "request_initiated", 0, b"POST three.test", renderer);
    // One without a host, and one whose record names nothing.
    let data = json!({"scheme_class": 5});
    store.event(4, "request_started", 0, b"GET ", data);
    store.event(5, "request_completed", 0, b"", json!({}));
    // A target with a port and no scheme, and one with both.
    let target = |scheme: u8, port: u16, text: &[u8]| {
        let mut target = vec![0u8; 128];
        (target[0], target[2], target[4], target[8]) = (2, 128, text.len() as u8, scheme);
        target[10..12].copy_from_slice(&port.to_le_bytes());
        target[12..12 + text.len()].copy_from_slice(text);
        target
    };
    for (request, scheme, port) in [(6, 0u8, 8080u16), (7, 2, 0)] {
        let start = store.event(request, "request_started", 0, b"GET four.test", json!({}));
        let target = target(scheme, port, b"/a?b=1");
        store.event(request, "request_target", start, &target, json!({}));
    }
    // Schemes that are not the web's: with a class of their own, spelled out in
    // the record, and one that an earlier browser did not name.
    for (request, kind, class, named, text) in [
        (8, "request_initiated", 16, "GET settings", "/x"),
        (9, "request_initiated", 15, "GET myapp:", "open"),
        (10, "request_initiated", 15, "GET ", "open"),
        (11, "request_started", 15, "GET ftp://files.test", "/x"),
        (12, "request_started", 15, "GET myapp:", "open"),
        (13, "request_started", 15, "GET ", "open"),
    ] {
        let set = json!({"scheme_class": class});
        let start = store.event(request, kind, 0, named.as_bytes(), set);
        let target = target(0, 0, text.as_bytes());
        store.event(request, "request_target", start, &target, json!({}));
    }
    // Where a redirect went that nothing followed.
    for (request, named) in [(14, b"GET myapp:".as_slice()), (15, b"GET ")] {
        let set = json!({"scheme_class": 1});
        let start = store.event(request, "request_started", 0, b"GET one.test", set);
        let set = json!({"status_code": 302});
        let hop = store.event(request, "request_redirected", start, named, set);
        store.event(
            request,
            "request_target",
            hop,
            &target(0, 0, b"open"),
            json!({}),
        );
        let end = b"failed; redirect_not_followed";
        store.event(
            request,
            "request_failed",
            hop,
            end,
            json!({"error_code": -3}),
        );
    }
    store.write(&server);
    let log = archive(&server, "").await;
    let shown: Vec<(&str, &str, Vec<&str>)> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let request = &entry["request"];
            let comment = request
                .get("comment")
                .map_or("", |text| text.as_str().unwrap());
            let url = request["url"].as_str().unwrap();
            assert!(url::Url::parse(url).is_ok(), "{url}");
            assert_eq!(entry["_reb"]["url_complete"], comment.is_empty(), "{url}");
            (url, comment, reasons(entry, "url"))
        })
        .collect();
    let unknown = "The scheme of this URL is not known: `unknown` stands for it.";
    let host = "Only the host of this URL is known: `unknown` stands for its scheme.";
    let both = "Only the scheme and host of this URL are known.";
    assert_eq!(
        shown,
        [
            ("http://one.test", both, vec!["host_only"]),
            ("unknown://two.test", host, vec!["host_only"]),
            ("unknown://example.test", host, vec!["host_only"]),
            ("https://three.test", both, vec!["host_only"]),
            (
                "data:",
                "Only the scheme of this URL is known.",
                vec!["host_only"]
            ),
            (
                "unknown:",
                "Nothing of this URL is known.",
                vec!["host_only"]
            ),
            (
                "unknown://four.test:8080/a?b=1",
                unknown,
                vec!["scheme_unknown"]
            ),
            ("https://four.test/a?b=1", "", vec![]),
            ("chrome://settings/x", "", vec![]),
            ("myapp:open", "", vec![]),
            ("unknown:open", unknown, vec!["scheme_unknown"]),
            ("ftp://files.test/x", "", vec![]),
            ("myapp:open", "", vec![]),
            ("unknown:open", unknown, vec!["scheme_unknown"]),
            ("http://one.test", both, vec!["host_only"]),
            ("http://one.test", both, vec!["host_only", "scheme_unknown"]),
        ]
    );
    let sent_to = |entry: usize| log["entries"][entry]["response"]["redirectURL"].clone();
    assert_eq!([sent_to(14), sent_to(15)], ["myapp:open", "unknown:open"]);
    let redirect = &log["entries"][0]["response"];
    assert_eq!(redirect["redirectURL"], "unknown://two.test");
    // The backend map does not take the URL of a bare host for the path `/`.
    let map: Value = server.get("/api/backend-map").await.json().await.unwrap();
    assert_eq!(
        map["coverage"]["entries_with_urls"], 2,
        "{}",
        map["coverage"]
    );
}
