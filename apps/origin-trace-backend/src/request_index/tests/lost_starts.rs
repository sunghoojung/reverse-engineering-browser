//! WebSockets whose start was lost: what a connection says of itself keeps
//! its row (protocol/request-index-v2.md).
use super::*;

const FIRST: u64 = (1 << 48) + 20;

/// A `websocket_opened`, or a `websocket_closed` by the server with code 1000.
fn record(kind: &str) -> Vec<u8> {
    let mut bytes = vec![1, 0, 128, 0];
    bytes.resize(128, 0);
    if kind == "websocket_opened" {
        (bytes[4], bytes[6]) = (8, 101);
    } else {
        (bytes[4], bytes[5], bytes[12]) = (2, 7, 101);
        bytes[6..8].copy_from_slice(&1000u16.to_le_bytes());
    }
    bytes
}

pub(super) fn lost_starts(store: &mut Store) {
    let of_page = |request: u64| {
        json!({"initiator_process_id": 41, "initiator_request_id": request, "tab_id": 3,
            "browser_context_id_high": "5", "browser_context_id_low": "6"})
    };
    let mut push = |request: u64, page: u64, kind: &str| {
        let set = merge(of_page(page), json!({"parent_event_id": "1"}));
        store.push(7, request, kind, &record(kind), set);
    };
    // Nothing but its own records are left of the first.
    push(FIRST, 150, "websocket_opened");
    push(FIRST, 150, "websocket_closed");
    // The page's start is there, the browser's is not.
    let host = b"GET socket.example.test";
    let set = json!({"scheme_class": 4});
    store.push(41, 151, "request_initiated", host, set);
    let set = merge(of_page(151), json!({"parent_event_id": "1"}));
    let opened = record("websocket_opened");
    store.push(7, FIRST + 1, "websocket_opened", &opened, set);
    // The server's answer comes before what makes the row a WebSocket.
    let answer = merge(of_page(152), json!({"status_code": 101}));
    store.push(7, FIRST + 2, "response_started", b"", answer.clone());
    let set = merge(of_page(152), json!({"parent_event_id": "1"}));
    store.push(7, FIRST + 2, "websocket_opened", &opened, set);
    store.push(7, FIRST + 2, "request_completed", b"completed", answer);
    // A record that is damaged says nothing of its request.
    let set = merge(of_page(153), json!({"parent_event_id": "1"}));
    store.push(7, FIRST + 3, "websocket_opened", &[9; 128], set);
}

#[test]
fn a_connection_without_its_start_still_has_a_row() {
    let (_root, mut index) = stopped::store(lost_starts);
    let answer = page(&mut index, "sort=capture&order=asc");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["id"].as_str().unwrap(),
                row["type"].as_str().unwrap(),
                row["path"].as_str().unwrap(),
                row["status"].to_string(),
                row["socket"]["state"].as_str().unwrap(),
                row["root"]["request_id"].as_str().unwrap().to_owned(),
                row["records"].as_u64().unwrap(),
            )
        })
        .collect();
    let first = |more: u64| (FIRST + more).to_string();
    let (known, unknown) = ("socket.example.test", "Unidentified network event");
    let pending = || "\"pending\"".to_owned();
    assert_eq!(
        rows,
        [
            (
                "S1:R41:150",
                "socket",
                unknown,
                pending(),
                "closed",
                first(0),
                2
            ),
            (
                "S1:R41:151",
                "socket",
                known,
                pending(),
                "open",
                "151".into(),
                2
            ),
            (
                "S1:R41:152",
                "socket",
                unknown,
                "101".into(),
                "open",
                first(2),
                3
            ),
        ]
    );
    assert_eq!(answer["requests"][0]["tab_id"], "3");
}
