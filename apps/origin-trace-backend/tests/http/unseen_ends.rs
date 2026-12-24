//! A request whose end the browser did not see, because the network service
//! was stopped or the session ended first: what had arrived is stored, and no
//! answer calls it whole.
use crate::request_har::{Store, archive, entries, reasons};
use crate::support::{Server, assert_contract_response};
use crate::worker_answers::proxy;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Request `id` with a response, and the response's sequence number.
fn answered(store: &mut Store, id: u64, mime: &[u8], kind: u64) -> u64 {
    let set = proxy(json!({"resource_type": kind, "scheme_class": 2}));
    let start = store.event(id, "request_started", 0, b"GET example.test", set);
    let set = proxy(json!({"status_code": 200}));
    store.event(id, "response_started", start, mime, set)
}

/// The body record of `response`, whose end the browser saw when `seen`.
fn body(store: &mut Store, id: u64, response: u64, bytes: &[u8], seen: bool) {
    let mut payload = vec![0u8; 128];
    let state = if bytes.is_empty() { 6 } else { 1 };
    let flags = if seen { 0 } else { 0x20 };
    payload[..6].copy_from_slice(&[3, 0, 128, 0, state, flags]);
    (payload[8], payload[16]) = (bytes.len() as u8, bytes.len() as u8);
    let mut artifact = "0".to_owned();
    if !bytes.is_empty() {
        payload[32..64].copy_from_slice(&Sha256::digest(bytes));
        artifact = store.artifact("response_body", "network_response", response, bytes);
    }
    let set = proxy(json!({"artifact_id": artifact}));
    store.event(id, "response_body", response, &payload, set);
}

async fn read(server: &Server, route: &str) -> Value {
    let bytes = assert_contract_response(server.get(route).await, "get", route, 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn an_answer_whose_end_was_not_seen_is_not_called_whole() {
    let server = Server::start().await;
    let mut store = Store::default();
    let mut bodies = Vec::new();
    for (id, bytes, seen) in [
        (50, &b"half"[..], false),
        (51, b"", false),
        // The browser saw the end of this one.
        (52, b"whole", true),
        // The page went away with this one before its end.
        (53, b"gone", false),
    ] {
        let response = answered(&mut store, id, b"text/plain", 13);
        body(&mut store, id, response, bytes, seen);
        bodies.push(response);
    }
    let set = proxy(json!({"decoded_body_length": "5", "encoded_data_length": "5"}));
    store.event(52, "request_completed", bodies[2], b"completed", set);
    let set = proxy(json!({"error_code": -3}));
    store.event(53, "request_failed", bodies[3], b"proxy_destroyed", set);
    // Older browsers marked no script; its request has no end either.
    let response = answered(&mut store, 54, b"text/javascript", 3);
    store.artifact(
        "javascript",
        "network_response",
        response,
        b"const half = [",
    );
    // One that was not answered yet, and a WebSocket, which is open by design.
    for (id, kind) in [(55, 0), (56, 12)] {
        let set = proxy(json!({"resource_type": 6, "loader_kind": kind, "scheme_class": 2}));
        store.event(id, "request_started", 0, b"GET example.test", set);
    }
    store.write(&server);

    let rows = read(&server, "/api/requests").await;
    let log = archive(&server, "").await;
    let unseen: &[&str] = &["unobserved"];
    for (id, case, status, outcome, missing, text) in [
        (50, "unobserved", json!(200), "pending", unseen, "half"),
        (51, "unobserved", json!(200), "pending", unseen, ""),
        (52, "captured", json!(200), "complete", &[], "whole"),
        (
            53,
            "unobserved",
            json!("incomplete"),
            "incomplete",
            unseen,
            "gone",
        ),
        (
            54,
            "source_artifact",
            json!(200),
            "pending",
            unseen,
            "const half = [",
        ),
        (55, "pending", json!("pending"), "pending", &["pending"], ""),
    ] {
        let wanted = json!(id.to_string());
        let row = rows["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["members"][0]["request_id"] == wanted)
            .unwrap();
        assert_eq!(row["response_body"]["case"], case, "{id}");
        assert_eq!(row["status"], status, "{id}");
        assert_eq!(row["duration_ns"].is_null(), outcome == "pending", "{id}");
        let entry = entries(&log, id)[0];
        assert_eq!(entry["_reb"]["outcome"], outcome, "{id}");
        assert_eq!(reasons(entry, "response_body"), missing, "{id}");
        assert_eq!(entry["_reb"]["response_body"], case, "{id}");
        let answer = &entry["response"];
        assert_eq!(answer["status"], json!(status.as_u64().unwrap_or(0)));
        assert_eq!(answer["content"]["text"].as_str().unwrap_or(""), text);
        let comment = answer["content"]["comment"].as_str().unwrap_or("");
        let said = "The end of this body was not seen (unobserved): this is what arrived.";
        assert_eq!(
            comment == said,
            !missing.is_empty() && !text.is_empty(),
            "{id}"
        );
    }
    assert_eq!(log["_reb"]["complete"], false);

    let summary = read(&server, "/api/session/summary").await;
    let cases = summary["response_bodies"]["cases"].as_array().unwrap();
    let counted = cases
        .iter()
        .find(|item| item["case"] == "unobserved")
        .unwrap();
    assert_eq!(counted["count"], "3");
    assert!(
        counted["meaning"]
            .as_str()
            .unwrap()
            .starts_with("its end was not seen")
    );
    let verdict = read(&server, "/api/session/completeness").await;
    let cause = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cause| cause["code"] == "requests_without_end")
        .unwrap();
    assert_eq!(
        (&cause["certainty"], &cause["count"]),
        (&json!("exclusion"), &json!("4"))
    );

    // The index counts a request once however its records reach it.
    store.event(
        50,
        "request_completed",
        bodies[0],
        b"completed",
        proxy(json!({})),
    );
    store.write(&server);
    let verdict = read(&server, "/api/session/completeness").await;
    let causes = verdict["causes"].as_array().unwrap().iter();
    let open = causes
        .clone()
        .find(|cause| cause["code"] == "requests_without_end")
        .unwrap();
    assert_eq!(open["count"], "3");
}
