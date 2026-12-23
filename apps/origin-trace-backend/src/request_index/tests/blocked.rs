//! Responses whose body the browser kept from the page that asked, and
//! requests it refused before they were sent (protocol/native-network-v3.md
//! "Bodies the browser blocked", "Requests blocked before the network").
use super::body_fixtures::body;
use super::*;

/// A fetch that read an empty answer in place of 44 announced bytes, the same
/// with no announced size, and an image load that failed for it.
pub(super) fn blocked(store: &mut Store) {
    let tab = |extra: Value| {
        merge(
            json!({"tab_id": 20, "browser_context_id_high": "5", "browser_context_id_low": "6"}),
            extra,
        )
    };
    for (request, announced) in [(1280, 44), (1281, 0)] {
        let set = tab(json!({"resource_type": 13, "scheme_class": 2}));
        store.push(7, request, "request_started", b"GET orb.test", set);
        let set = tab(json!({"status_code": 200}));
        let response = store.push(7, request, "response_started", b"; protocol=h2", set);
        let mut record = body(14, announced, 0, 0);
        record[0] = 4;
        let set = tab(json!({"parent_event_id": response}));
        store.push(7, request, "response_body", &record, set);
        // Its end reports zeros, whatever the server sent.
        store.push(
            7,
            request,
            "request_completed",
            b"completed",
            tab(json!({})),
        );
    }
    let set = tab(json!({"resource_type": 4, "scheme_class": 2}));
    store.push(7, 1282, "request_started", b"GET orb.test", set);
    let set = tab(json!({"error_code": -32}));
    store.push(7, 1282, "request_failed", b"failed", set);
}

/// Two requests Blink refused itself, one for a reason of a later browser, one
/// that an extension refused with the same error, and a WebSocket too many.
pub(super) fn refused(store: &mut Store) {
    let ends: [(&[u8], i64, u64); 4] = [
        (b"blocked_before_network; csp", -30, 2),
        (b"blocked_before_network; something_new", -20, 2),
        (b"failed", -20, 2),
        (b"too_many_sockets", -12, 4),
    ];
    for (at, (payload, error, scheme)) in ends.into_iter().enumerate() {
        let request = 1283 + at as u64;
        let set = json!({"loader_kind": 16, "scheme_class": scheme});
        store.push(53, request, "request_initiated", b"GET no.test", set);
        let set = json!({"scheme_class": scheme, "error_code": error});
        store.push(53, request, "request_failed", payload, set);
    }
}

#[test]
fn a_request_blink_refused_names_its_reason() {
    let (_root, mut index) = stopped::store(refused);
    let answer = page(&mut index, "sort=capture&order=asc");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            json!([
                row["status"],
                row["blocked_reason"],
                row["error_code"],
                row["response_body"]["case"],
            ])
        })
        .collect();
    let case = "failed_before_response";
    assert_eq!(
        json!(rows),
        json!([
            ["failed", "csp", -30, case],
            ["failed", "other", -20, case],
            ["failed", null, -20, case],
            ["failed", "too_many_sockets", -12, "websocket"],
        ])
    );
}

#[test]
fn a_blocked_body_is_never_an_empty_one() {
    let (_root, mut index) = stopped::store(blocked);
    let answer = page(&mut index, "sort=capture&order=asc");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let body = &row["response_body"];
            json!([
                row["status"],
                body["case"],
                body["body_length"],
                row["transfer_size"],
                row["resource_size"],
            ])
        })
        .collect();
    assert_eq!(
        json!(rows),
        json!([
            [200, "blocked_by_orb", "44", null, null],
            [200, "blocked_by_orb", "0", null, null],
            ["failed", "blocked_by_orb", null, null, null],
        ])
    );
}
