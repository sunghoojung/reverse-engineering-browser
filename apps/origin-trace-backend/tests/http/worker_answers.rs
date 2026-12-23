//! What a service worker answered, a race it had with the server, and requests
//! the browser made or refused itself, as the exports and the verdict say them
//! (protocol/native-network-v3.md "What a service worker answers").
use crate::request_har::{Store, archive, entries, reasons};
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The namespace the browser numbers these answers in.
const ANSWER: u64 = (1 << 52) + (1 << 51);
const PREFLIGHT: u64 = 1 << 52;

fn merge(mut value: Value, extra: Value) -> Value {
    for (key, field) in extra.as_object().unwrap() {
        value[key] = field.clone();
    }
    value
}
/// A record of the page's renderer.
fn page(extra: Value) -> Value {
    merge(json!({"process_id": 9, "scheme_class": 2}), extra)
}
/// A record of the network proxy.
pub(crate) fn proxy(extra: Value) -> Value {
    let context = json!({"browser_context_id_high": "5", "browser_context_id_low": "6"});
    merge(context, extra)
}
/// A record of the network proxy for the renderer's request `asked`.
fn raced(asked: u64, extra: Value) -> Value {
    let link = json!({"initiator_process_id": 9, "initiator_request_id": asked});
    proxy(merge(link, extra))
}

pub(crate) fn target(store: &mut Store, request: u64, parent: u64, url: &[u8], set: Value) {
    let mut payload = vec![0u8; 128];
    (payload[0], payload[2], payload[8]) = (2, 128, 2);
    payload[4..8].copy_from_slice(&(url.len() as u32).to_le_bytes());
    payload[12..12 + url.len()].copy_from_slice(url);
    store.event(request, "request_target", parent, &payload, set);
}

/// A header block: `source` 1 is the browser's, 2 what the network reported.
/// `set` may name its `status_code` and `hop`.
pub(crate) fn headers(
    store: &mut Store,
    at: (u64, u64),
    kind: &str,
    source: u8,
    block: &[u8],
    set: Value,
) {
    let status = set["status_code"].as_u64().unwrap_or(0) as u16;
    let hop = set["hop"].as_u64().unwrap_or(0) as u32;
    let mut payload = vec![0u8; 128];
    (payload[0], payload[2], payload[4], payload[5]) = (2, 128, source, 1);
    payload[6] = u8::from(kind == "request_headers" && source == 1);
    payload[8] = block.iter().filter(|byte| **byte == b'\n').count() as u8;
    payload[12] = block.len() as u8;
    payload[16..20].copy_from_slice(&hop.to_le_bytes());
    payload[20..22].copy_from_slice(&status.to_le_bytes());
    payload[48..80].copy_from_slice(&Sha256::digest(block));
    let creator = store.next();
    let artifact = store.artifact(kind, "network_request", creator, block);
    let mut set = merge(set, json!({"artifact_id": artifact}));
    set.as_object_mut()
        .unwrap()
        .retain(|key, _| key != "status_code" && key != "hop");
    store.event(at.0, kind, at.1, &payload, set);
}

fn body(store: &mut Store, request: u64, response: u64, bytes: &[u8], set: Value) {
    let mut payload = vec![0u8; 128];
    (payload[0], payload[2], payload[4]) = (3, 128, 1);
    (payload[8], payload[16]) = (bytes.len() as u8, bytes.len() as u8);
    payload[32..64].copy_from_slice(&Sha256::digest(bytes));
    let creator = store.next();
    let artifact = store.artifact("response_body", "network_response", creator, bytes);
    store.manifest.last_mut().unwrap()["creator_event_id"] = json!(response.to_string());
    let set = merge(set, json!({"artifact_id": artifact}));
    store.event(request, "response_body", response, &payload, set);
}

/// What the worker gave the request `asked`: `made`, with `block`.
fn answer(store: &mut Store, asked: u64, block: &[u8]) {
    let id = ANSWER + asked;
    let link = |extra: Value| {
        let link = json!({"initiator_process_id": 9, "initiator_request_id": asked});
        merge(link, extra)
    };
    let set = link(json!({"status_code": 200, "flags": 4}));
    let response = store.event(id, "response_started", 0, b"text/plain", set);
    let set = link(json!({"status_code": 200}));
    headers(store, (id, response), "response_headers", 1, block, set);
    body(store, id, response, b"made", link(json!({})));
}

/// The page asks for `url`, and says it is over with the worker's flag, as
/// Chromium does for a worker's answer and for a race the server won.
fn ask(store: &mut Store, request: u64, url: &[u8]) -> u64 {
    let start = store.event(
        request,
        "request_initiated",
        0,
        b"GET example.test",
        page(json!({})),
    );
    target(store, request, start, url, page(json!({})));
    start
}
fn end(store: &mut Store, request: u64, start: u64) {
    let set = page(json!({"status_code": 200, "flags": 4, "decoded_body_length": "4"}));
    store.event(request, "request_completed", start, b"completed", set);
}

/// The network attempt `id` of the page's request `asked`.
fn attempt(store: &mut Store, id: u64, asked: u64) -> u64 {
    let set = raced(asked, json!({"resource_type": 13, "scheme_class": 2}));
    let sent = store.event(id, "request_started", 0, b"GET example.test", set);
    target(store, id, sent, b"/raced", raced(asked, json!({})));
    for source in [1, 2] {
        let block = b"Accept: */*\r\nX-Sent: yes\r\n";
        let set = raced(asked, json!({}));
        headers(store, (id, sent), "request_headers", source, block, set);
    }
    sent
}
/// What the server said to it.
fn served(store: &mut Store, id: u64, asked: u64, sent: u64, status: u16, bytes: &[u8]) {
    let set = raced(asked, json!({"status_code": status}));
    let head = store.event(id, "response_started", sent, b"text/html; protocol=h2", set);
    let set = raced(asked, json!({"status_code": status}));
    let block = b"Server: nginx\r\n";
    headers(store, (id, head), "response_headers", 2, block, set);
    body(store, id, head, bytes, raced(asked, json!({})));
    let length = bytes.len().to_string();
    let set = raced(
        asked,
        json!({"status_code": status, "decoded_body_length": length}),
    );
    store.event(id, "request_completed", head, b"completed", set);
}

/// The entry of the request for `path`.
fn at<'a>(log: &'a Value, path: &str) -> &'a Value {
    let mut entries = log["entries"].as_array().unwrap().iter();
    let ends = |entry: &&Value| entry["request"]["url"].as_str().unwrap().ends_with(path);
    entries.find(ends).unwrap()
}

async fn get(server: &Server, route: &str, query: &str) -> Value {
    let response = server.get(&format!("{route}?{query}")).await;
    let bytes = assert_contract_response(response, "get", route, 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

/// A worker's own answer and a race it won are the page's response, and
/// neither the entry nor the map takes them for the server's.
#[tokio::test]
async fn a_service_workers_answer_is_never_taken_for_the_servers() {
    const MADE: &[u8] = b"Content-Type: text/plain\r\nServer: Vercel\r\nX-Powered-By: Next.js\r\n";
    let mut store = Store::default();
    let start = ask(&mut store, 41, b"/made");
    answer(&mut store, 41, MADE);
    end(&mut store, 41, start);
    let start = ask(&mut store, 43, b"/raced");
    let sent = attempt(&mut store, 60, 43);
    answer(&mut store, 43, MADE);
    served(&mut store, 60, 43, sent, 500, b"broken");
    end(&mut store, 43, start);

    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "credential_values=1").await;
    assert_eq!(log["entries"].as_array().unwrap().len(), 2, "{log}");
    let made = json!([{"name": "Content-Type", "value": "text/plain"},
        {"name": "Server", "value": "Vercel"}, {"name": "X-Powered-By", "value": "Next.js"}]);
    let (own, won) = (at(&log, "/made"), at(&log, "/raced"));
    for entry in [own, won] {
        assert_eq!(entry["response"]["status"], 200, "{entry}");
        assert_eq!(entry["response"]["headers"], made, "{entry}");
        assert_eq!(entry["response"]["content"]["text"], "made", "{entry}");
        assert_eq!(entry["_reb"]["from_service_worker"], true, "{entry}");
        let comment = entry["comment"].as_str().unwrap();
        assert!(
            comment.starts_with("A service worker answered"),
            "{comment}"
        );
    }
    assert_eq!(won["_reb"]["race_network"], true, "{won}");
    let network = &won["_reb"]["network_answer"];
    assert_eq!(network["status"], 500, "{won}");
    let real = json!([{"name": "Server", "value": "nginx"}]);
    assert_eq!(network["headers"], real, "{won}");
    let refused = network["response_body_artifact_id"].as_str().unwrap();
    assert!(
        store
            .manifest
            .iter()
            .any(|line| line["artifact_id"] == refused)
    );

    // The map has the host's 500 and its server, and nothing of the worker's.
    let map = get(&server, "/api/backend-map", "").await;
    let text = map.to_string();
    assert!(
        !text.contains("Vercel") && !text.contains("Next.js"),
        "{map}"
    );
    assert!(text.contains("nginx"), "{map}");
    assert_eq!(map["coverage"]["service_worker_entries"], 2, "{map}");

    // The request's own ID names the answer, whose ID has the headers.
    for request in [41, 43] {
        let route = "/api/request-headers";
        let query = |id: u64| format!("session_id=1&request_id={id}&credential_values=1");
        let asked = get(&server, route, &query(request)).await;
        assert_eq!(asked["hops"], json!([]), "{asked}");
        let id = (ANSWER + request).to_string();
        let named = json!({"session_id": "1", "process_id": 7, "request_id": id});
        assert_eq!(asked["service_worker_answer"], named, "{asked}");
        let given = get(&server, route, &query(ANSWER + request)).await;
        assert_eq!(given["service_worker_answer"], Value::Null, "{given}");
        let blocks = given["hops"][0]["response"].as_array().unwrap();
        assert_eq!(blocks[0]["header_count"], 3, "{given}");
    }
}

/// The server's answer to a race it won is the page's response, and no answer
/// of the worker is missing: there was none to record.
#[tokio::test]
async fn a_race_the_server_won_lost_no_answer_of_the_worker() {
    let mut store = Store::default();
    let start = ask(&mut store, 43, b"/raced");
    let sent = attempt(&mut store, 60, 43);
    served(&mut store, 60, 43, sent, 200, b"served");
    end(&mut store, 43, start);
    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "credential_values=1").await;
    let entry = at(&log, "/raced");
    assert_eq!(entry["response"]["content"]["text"], "served", "{entry}");
    assert_eq!(entry["_reb"]["race_network"], true, "{entry}");
    assert_eq!(entry["_reb"]["network_answer"], Value::Null, "{entry}");
    let comment = entry["comment"].as_str().unwrap();
    assert!(comment.contains("is what the server sent"), "{comment}");
    let map = get(&server, "/api/backend-map", "").await;
    assert!(map.to_string().contains("nginx"), "{map}");
    assert_eq!(map["coverage"]["service_worker_entries"], 0, "{map}");

    let verdict = get(&server, "/api/session/completeness", "").await;
    let causes = verdict["causes"].as_array().unwrap();
    let cause = |code: &str| causes.iter().find(|cause| cause["code"] == code);
    assert_eq!(cause("worker_answers_not_recorded"), None, "{verdict}");
    // This store does not show whether its browser records workers' answers.
    let undecided = cause("worker_race_undecided").unwrap();
    assert_eq!(undecided["certainty"], "unproven", "{verdict}");
    assert_eq!(undecided["count"], "1", "{verdict}");
}

/// A preflight's answer has a body only when its headers say so, and the body
/// of a request Blink refused is named: it was in the page, and nowhere else.
#[tokio::test]
async fn preflights_and_refused_requests_name_only_the_bodies_there_were() {
    let mut store = Store::default();
    let set = proxy(json!({"resource_type": 13, "loader_kind": 3, "scheme_class": 2}));
    let put = store.event(70, "request_started", 0, b"PUT example.test", set);
    let answers: [(u16, &[u8]); 4] = [
        (200, b"Allow: PUT\r\nContent-Length: 0\r\n"),
        (204, b"Allow: PUT\r\n"),
        (200, b"Allow: PUT\r\n"),
        (200, b"Allow: PUT\r\nContent-Length: 2\r\n"),
    ];
    for (number, (status, block)) in (1..).zip(answers) {
        let request = PREFLIGHT + number;
        let set = proxy(json!({"resource_type": 13, "loader_kind": 11, "scheme_class": 2}));
        let start = store.event(
            request,
            "request_started",
            put,
            b"OPTIONS example.test",
            set,
        );
        let set = proxy(json!({"status_code": status}));
        let payload = b"; protocol=h2";
        let head = store.event(request, "response_started", start, payload, set.clone());
        let at = (request, head);
        headers(&mut store, at, "response_headers", 2, block, set.clone());
        store.event(request, "request_completed", head, b"completed", set);
    }
    for (request, method, url) in [
        (80, "POST", b"/refused-post".as_slice()),
        (81, "GET", b"/refused-get"),
    ] {
        let payload = format!("{method} refused.test");
        let start = store.event(
            request,
            "request_initiated",
            0,
            payload.as_bytes(),
            page(json!({})),
        );
        target(&mut store, request, start, url, page(json!({})));
        let set = page(json!({"error_code": -30}));
        let reason = b"blocked_before_network; csp";
        store.event(request, "request_failed", start, reason, set);
    }
    let server = Server::start().await;
    store.write(&server);
    let log = archive(&server, "credential_values=1").await;
    for (number, gaps) in [
        (1, vec![]),
        (2, vec![]),
        (3, vec!["preflight"]),
        (4, vec!["preflight"]),
    ] {
        let entry = entries(&log, PREFLIGHT + number)[0];
        assert_eq!(reasons(entry, "response_body"), gaps, "{entry}");
    }
    assert_eq!(
        reasons(at(&log, "/refused-post"), "request_body"),
        ["no_record"]
    );
    assert_eq!(at(&log, "/refused-get")["_reb"]["missing"], json!([]));

    let map = get(&server, "/api/backend-map", "").await;
    assert_eq!(map["coverage"]["page_refused_entries"], 2, "{map}");
    let mut hosts = map["hosts"].as_array().unwrap().iter();
    let refused = hosts.find(|host| host["host"] == "refused.test").unwrap();
    assert_eq!(refused["statuses"], json!({"none": 2}), "{refused}");
    assert_eq!(map["coverage"]["preflight_entries"], 4, "{map}");
}
