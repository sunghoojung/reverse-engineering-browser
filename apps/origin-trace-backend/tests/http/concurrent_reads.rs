//! Many clients reading one session at once: every read answers, whichever
//! locks and reader slots the others hold.
use crate::support::{Server, jsonl};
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
