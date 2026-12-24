//! Rows for every response body case, from captured through refused.
use super::fixtures::reuse;
use super::*;

/// A `response_body` payload: state, lengths, partial index and, with a
/// retained body, a nonzero digest (protocol/native-network-v3.md).
pub(super) fn body(state: u8, length: u64, captured: u64, partial: u16) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[..4].copy_from_slice(&[1, 0, 128, 0]);
    bytes[4] = state;
    bytes[8..16].copy_from_slice(&length.to_le_bytes());
    bytes[16..24].copy_from_slice(&captured.to_le_bytes());
    bytes[28..30].copy_from_slice(&partial.to_le_bytes());
    if captured != 0 {
        bytes[32..64].fill(0xab);
    }
    bytes
}
/// Every reason a row's body is or is not retained, and a reuse that names
/// the request whose response it reused.
pub(super) fn response_bodies(store: &mut Store) {
    let context =
        json!({"tab_id": 3, "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let browser = |request: u64| {
        merge(
            context.clone(),
            json!({"initiator_process_id": 61, "initiator_request_id": request}),
        )
    };
    let child = |parent: &str, artifact: &str, request: u64| {
        merge(
            browser(request),
            json!({"parent_event_id": parent, "artifact_id": artifact}),
        )
    };
    // Retained: a partial snapshot, then the ended body supersedes it.
    store.push(
        61,
        20,
        "request_initiated",
        b"GET bodies.example.test",
        json!({}),
    );
    store.push(
        7,
        960,
        "request_started",
        b"GET bodies.example.test",
        merge(browser(20), json!({"resource_type": 13})),
    );
    let response = store.push(
        7,
        960,
        "response_started",
        b"application/json",
        merge(browser(20), json!({"status_code": 200})),
    );
    store.push(
        7,
        960,
        "response_body",
        &body(3, 40, 40, 1),
        child(&response, "77", 20),
    );
    store.push(
        7,
        960,
        "response_body",
        &body(1, 90, 90, 0),
        child(&response, "78", 20),
    );
    store.push(
        7,
        960,
        "request_completed",
        b"completed",
        merge(
            browser(20),
            json!({"status_code": 200, "decoded_body_length": "90"}),
        ),
    );
    // A memory-cache reuse naming that request (payload version 2, bit 2).
    let mut named = reuse(5, false, b"bodies.example.test");
    (named[0], named[5]) = (2, 4);
    store.push(
        61,
        21,
        "memory_cache_reuse",
        &named,
        json!({"scheme_class": 2, "loader_kind": 16, "tab_id": 3, "status_code": 200,
            "decoded_body_length": "90", "initiator_process_id": 61, "initiator_request_id": 20}),
    );
    // Not modified, and a malformed record (captured past its length).
    store.push(
        7,
        961,
        "request_started",
        b"GET bodies.example.test",
        merge(browser(23), json!({})),
    );
    let cached = store.push(
        7,
        961,
        "response_started",
        b"application/json",
        merge(browser(23), json!({"status_code": 304})),
    );
    store.push(
        7,
        961,
        "response_body",
        &body(7, 0, 0, 0),
        child(&cached, "0", 23),
    );
    store.push(
        7,
        962,
        "request_started",
        b"GET bodies.example.test",
        merge(browser(24), json!({})),
    );
    let broken = store.push(
        7,
        962,
        "response_started",
        b"application/json",
        merge(browser(24), json!({"status_code": 200})),
    );
    store.push(
        7,
        962,
        "response_body",
        &body(1, 4, 9, 0),
        child(&broken, "79", 24),
    );
    // A redirect with nothing after it, and a request cancelled before any response.
    store.push(
        7,
        963,
        "request_started",
        b"GET bodies.example.test",
        merge(browser(25), json!({})),
    );
    store.push(
        7,
        963,
        "request_redirected",
        b"GET bodies.example.test",
        merge(browser(25), json!({"status_code": 302})),
    );
    store.push(
        7,
        964,
        "request_started",
        b"GET bodies.example.test",
        merge(browser(26), json!({})),
    );
    store.push(
        7,
        964,
        "request_failed",
        b"failed",
        merge(browser(26), json!({"error_code": -3})),
    );
    // A service worker answered the page in the renderer.
    store.push(
        61,
        22,
        "request_initiated",
        b"GET sw.example.test",
        json!({"scheme_class": 2, "loader_kind": 16, "tab_id": 3}),
    );
    store.push(61, 22, "request_completed", b"completed",
        json!({"scheme_class": 2, "tab_id": 3, "status_code": 200, "decoded_body_length": "12", "flags": 4}));
    // The redirect above then ends without another response: redirected.
    store.push(
        7,
        963,
        "request_completed",
        b"completed",
        merge(browser(25), json!({})),
    );
    more_response_bodies(store);
}
/// The remaining body cases, refusals after snapshots, redirects that end
/// otherwise, and memory-cache reuses whose source is missing, cut,
/// partial, on another host or started later (renderers 62 and 63).
fn more_response_bodies(store: &mut Store) {
    let context =
        json!({"tab_id": 3, "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let browser = |request: u64| {
        merge(
            context.clone(),
            json!({"initiator_process_id": 62, "initiator_request_id": request}),
        )
    };
    let child = |parent: &str, artifact: &str, request: u64| {
        merge(
            browser(request),
            json!({"parent_event_id": parent, "artifact_id": artifact}),
        )
    };
    // A request ending with one record body: each pushes start, response, record.
    let mut answered = |request: u64, payload: Vec<u8>, artifact: &str, status: i64| {
        let id = 970 + request;
        store.push(
            7,
            id,
            "request_started",
            b"GET more.example.test",
            merge(browser(request), json!({})),
        );
        let response = store.push(
            7,
            id,
            "response_started",
            b"application/json",
            merge(browser(request), json!({"status_code": status})),
        );
        store.push(
            7,
            id,
            "response_body",
            &payload,
            child(&response, artifact, request),
        );
        response
    };
    const MIB: u64 = 1024 * 1024;
    answered(1, body(3, 30, 30, 1), "81", 200);
    answered(2, body(2, 20 * MIB, 16 * MIB, 0), "82", 200);
    answered(3, body(4, 10, 10, 0), "83", 200);
    answered(4, body(5, 0, 0, 0), "0", 200);
    answered(5, body(6, 0, 0, 0), "0", 200);
    // Version 2 bit 7: a byte bound withheld a snapshot the spacing allowed.
    let mut withheld = body(3, 30, 30, 1);
    (withheld[0], withheld[5]) = (2, 0x80);
    answered(12, withheld, "88", 200);
    // Bit 5: the browser saw no end of what arrived, or of nothing at all.
    for (request, length, state, artifact) in [(13, 10, 1, "90"), (14, 0, 6, "0")] {
        let mut unseen = body(state, length, length, 0);
        unseen[5] = 0x20;
        answered(request, unseen, artifact, 200);
    }
    // A refused end keeps the newest snapshot beside it; Traffic tries
    // the older one when the receiver refused the newest.
    let refused = answered(6, body(3, 30, 30, 1), "85", 200);
    store.push(
        7,
        976,
        "response_body",
        &body(3, 45, 45, 2),
        child(&refused, "89", 6),
    );
    store.push(
        7,
        976,
        "response_body",
        &body(12, 60, 0, 0),
        child(&refused, "0", 6),
    );
    // Ended with no response, and a redirect then a 304.
    store.push(
        7,
        977,
        "request_started",
        b"GET more.example.test",
        merge(browser(7), json!({})),
    );
    store.push(
        7,
        977,
        "request_completed",
        b"completed",
        merge(browser(7), json!({})),
    );
    store.push(
        7,
        978,
        "request_started",
        b"GET more.example.test",
        merge(browser(8), json!({})),
    );
    let hop = store.push(
        7,
        978,
        "request_redirected",
        b"GET more.example.test",
        merge(browser(8), json!({"status_code": 302})),
    );
    store.push(
        7,
        978,
        "response_body",
        &body(8, 0, 0, 0),
        child(&hop, "0", 8),
    );
    let cached = store.push(
        7,
        978,
        "response_started",
        b"application/json",
        merge(browser(8), json!({"status_code": 304})),
    );
    store.push(
        7,
        978,
        "response_body",
        &body(7, 0, 0, 0),
        child(&cached, "0", 8),
    );
    // A redirect then a failure, a cancel, or no end yet: never redirected.
    for (request, end) in [(9, Some(-105)), (10, Some(-3)), (11, None)] {
        let id = 970 + request;
        store.push(
            7,
            id,
            "request_started",
            b"GET more.example.test",
            merge(browser(request), json!({})),
        );
        store.push(
            7,
            id,
            "request_redirected",
            b"GET more.example.test",
            merge(browser(request), json!({"status_code": 302})),
        );
        if let Some(error) = end {
            store.push(
                7,
                id,
                "request_failed",
                b"failed",
                merge(browser(request), json!({"error_code": error})),
            );
        }
    }
    // Reuse sources: cut at the limit, and a snapshot.
    let source = |store: &mut Store, renderer: u64, payload: Vec<u8>, artifact: &str| {
        store.push(
            63,
            renderer,
            "request_initiated",
            b"GET src.example.test",
            json!({}),
        );
        let id = 990 + renderer;
        let joined = merge(
            context.clone(),
            json!({"initiator_process_id": 63, "initiator_request_id": renderer}),
        );
        store.push(
            7,
            id,
            "request_started",
            b"GET src.example.test",
            joined.clone(),
        );
        let response = store.push(
            7,
            id,
            "response_started",
            b"application/json",
            merge(joined.clone(), json!({"status_code": 200})),
        );
        store.push(
            7,
            id,
            "response_body",
            &payload,
            merge(
                joined,
                json!({"parent_event_id": response, "artifact_id": artifact}),
            ),
        );
    };
    let reuse_of = |store: &mut Store, renderer: u64, host: &[u8], source: Option<u64>| {
        let mut payload = reuse(1, false, host);
        let mut fields =
            json!({"scheme_class": 2, "loader_kind": 16, "tab_id": 3, "status_code": 200});
        if let Some(source) = source {
            (payload[0], payload[5]) = (2, 4);
            fields["initiator_process_id"] = json!(63);
            fields["initiator_request_id"] = json!(source);
        }
        store.push(63, renderer, "memory_cache_reuse", &payload, fields);
    };
    source(store, 1, body(2, 20 * MIB, 16 * MIB, 0), "86");
    reuse_of(store, 2, b"src.example.test", Some(1));
    source(store, 3, body(3, 50, 50, 1), "87");
    reuse_of(store, 4, b"src.example.test", Some(3));
    reuse_of(store, 5, b"src.example.test", Some(99));
    reuse_of(store, 6, b"other.example.test", Some(1));
    reuse_of(store, 7, b"src.example.test", Some(8));
    store.push(
        63,
        8,
        "request_initiated",
        b"GET src.example.test",
        json!({}),
    );
    // A version 1 reuse names no source.
    reuse_of(store, 9, b"src.example.test", None);
}
/// Answers without a body record, by who asked for them and what they said they
/// were: `(renderer request, ResourceType, payload, case)`. The browser keeps a
/// script or a module as an artifact of its own, whoever asked for it.
pub(super) const WITHOUT_RECORD: [(u64, i64, &str, &str); 9] = [
    // What a loader reads with fetch and evaluates itself.
    (1, 13, "text/javascript; protocol=h2", "source_artifact"),
    (2, 13, "application/wasm; protocol=h2", "source_artifact"),
    (3, 13, "Text/JScript; charset=utf-8", "source_artifact"),
    // A script is one whatever its server calls it.
    (4, 3, "text/plain; protocol=h2", "source_artifact"),
    (
        5,
        0,
        "application/x-javascript; protocol=h2",
        "source_artifact",
    ),
    // Any other answer has a body record in a session that keeps bodies.
    (6, 13, "text/plain; protocol=h2", "no_record"),
    (7, 10, "text/plain; protocol=h2", "no_record"),
    // Shields' own answer never reaches what stores scripts.
    (8, 3, "synthetic_shields; text/javascript", "no_record"),
    (9, 13, "synthetic_shields; text/javascript", "no_record"),
];
/// Renderer 65 asked for each of `WITHOUT_RECORD`.
pub(super) fn without_record(store: &mut Store) {
    for (request, resource, payload, _) in WITHOUT_RECORD {
        let joined = json!({"tab_id": 3, "browser_context_id_high": "5", "browser_context_id_low": "6",
            "initiator_process_id": 65, "initiator_request_id": request});
        let id = 1100 + request;
        store.push(
            7,
            id,
            "request_started",
            b"GET sources.example.test",
            merge(joined.clone(), json!({"resource_type": resource})),
        );
        store.push(
            7,
            id,
            "response_started",
            payload.as_bytes(),
            merge(joined.clone(), json!({"status_code": 200})),
        );
        store.push(7, id, "request_completed", b"completed", joined);
    }
}
