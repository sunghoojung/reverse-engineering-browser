//! Many clients reading one session at once: every read answers, whichever
//! locks and reader slots the others hold.
use crate::support::vm::vm_artifact;
use crate::support::{STALL, Server, jsonl};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

/// Reads of the request index beside reads that hold a reader slot and also
/// need that index. Taken in two orders, the slots and the index stopped each
/// other for good after a few answers. Alone each of these reads takes a few
/// milliseconds, so only a stop can reach the deadline.
#[tokio::test(flavor = "multi_thread")]
async fn many_readers_of_requests_and_their_details_all_get_answers() {
    const STOPPED: Duration = Duration::from_secs(60);
    const REQUESTS: usize = 12;
    let server = Server::start().await;
    let events: Vec<Value> = (0..REQUESTS * 2)
        .map(|at| {
            let (sequence, request) = (at + 1, at / 2 + 17);
            let kind = ["request_started", "response_completed"][at % 2];
            json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
                "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9",
                "artifact_id":"0","parent_event_id":"0","request_id":request.to_string(),"process_id":7,
                "thread_id":1,"tab_id":1,"category":"network","type":kind,"flags":0,"status_code":0,
                "error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":0,
                "initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex",
                "payload":"","payload_size":0,"payload_truncated":false})
        })
        .collect();
    server.file("events.jsonl", &jsonl(&events));
    server.wait_for_index().await;
    let server = Arc::new(server);
    let mut readers = tokio::task::JoinSet::new();
    for reader in 0..24 {
        let server = server.clone();
        readers.spawn(async move {
            for round in 0..40 {
                let request = (reader + round) % REQUESTS + 17;
                let path = match (reader + round) % 7 {
                    0 => format!("/api/request-headers?session_id=1&request_id={request}"),
                    1 => format!("/api/request-cookies?session_id=1&request_id={request}"),
                    2 => "/api/requests?limit=100".to_owned(),
                    3 => "/api/session/summary".to_owned(),
                    4 => {
                        format!("/api/request-stack?session_id=1&process_id=7&request_id={request}")
                    }
                    5 => format!("/api/cookie-provenance?session_id=1&name=sid{round}"),
                    // Six readers: at most eight calls may wait on purpose at once.
                    _ if reader % 4 == 0 => {
                        format!("/api/requests?limit=5&wait_ms=1&offset={}", round % 5)
                    }
                    _ => format!("/api/requests?limit=5&offset={}", round % 5),
                };
                let answer = server
                    .client
                    .get(format!("{}{path}", server.url))
                    .timeout(STOPPED)
                    .send()
                    .await
                    .unwrap_or_else(|error| panic!("{path} got no answer in {STOPPED:?}: {error}"));
                assert_eq!(answer.status(), 200, "{path}");
                answer.bytes().await.unwrap();
            }
        });
    }
    while let Some(reader) = readers.join_next().await {
        reader.unwrap();
    }
}

/// A client that stops reading keeps only its own answer waiting. Each of
/// these answers is more than the sockets hold, and there is one for every
/// reader slot and one more.
#[tokio::test]
async fn clients_that_stop_reading_a_graph_leave_the_reader_slots_free() {
    let server = Server::start().await;
    let body = "(drop (i64.const -9223372036854775808)) (br_if 0 (i32.const 0)) ".repeat(60_000);
    let module = wat::parse_str(format!("(module (func {body}))")).unwrap();
    let mut artifact = vm_artifact(&server.root.path().join("artifacts"), &module, "3");
    artifact["kind"] = json!("wasm");
    artifact["mime_type"] = json!("application/wasm");
    server.file("artifacts/manifest.jsonl", &jsonl(&[artifact]));
    let route = "/api/wasm/graph?artifact_id=1&function=0";
    let mut stopped = Vec::new();
    for reader in 0..5 {
        let answer = server
            .client
            .get(format!("{}{route}", server.url))
            .timeout(STALL)
            .send()
            .await
            .unwrap_or_else(|error| panic!("graph {reader} got no answer: {error}"));
        assert_eq!(answer.status(), 200);
        stopped.push(answer);
    }
    let other = server
        .client
        .get(format!("{}/api/wasm/functions?artifact_id=1", server.url))
        .timeout(STALL)
        .send()
        .await
        .expect("a read answers beside clients that stopped reading");
    assert_eq!(other.status(), 200);
    let health: Value = server.get("/api/health").await.json().await.unwrap();
    assert_eq!(health["api_calls"]["free_reader_slots"], 4);
    // Each of them still gets the whole answer when it reads on.
    for answer in stopped {
        let length = answer.content_length().expect("the length is known");
        assert!(length > 9 << 20, "{length}");
        let text = answer.bytes().await.unwrap();
        assert_eq!(text.len() as u64, length);
        let graph: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(graph["block_count"], 60_001);
    }
}
