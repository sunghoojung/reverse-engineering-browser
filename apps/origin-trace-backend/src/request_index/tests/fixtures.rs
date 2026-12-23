//! The Traffic parity fixture, stack rows and renderer-answered memory cache
//! reuse rows the index tests and the parity golden share.
use super::*;

pub(super) fn target(scheme: u8, port: u16, text: &[u8], length: u32) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&128u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    bytes[8] = scheme;
    bytes[10..12].copy_from_slice(&port.to_le_bytes());
    let prefix = text.len().min(116);
    bytes[12..12 + prefix].copy_from_slice(&text[..prefix]);
    bytes
}
/// Names a language's own order and the order of their code points sort
/// differently: case, punctuation, digits, accents, and letters on either
/// side of the surrogates UTF-16 writes an emoji with.
pub(super) const NAMES: [&str; 14] = [
    "ab.js", "a-b.js", "a_b.js", "Ab.js", "AB.js", "a.js", "B.js", "b.js", "10.js", "9.js", "é.js",
    "z.js", "🙂.js", "ｚ.js",
];
pub(super) fn names(store: &mut Store) {
    for (at, name) in NAMES.iter().enumerate() {
        let request = 7100 + at as u64;
        let start = store.push(
            7,
            request,
            "request_started",
            b"GET names.example.test",
            json!({}),
        );
        let text = format!("/{name}");
        store.push(
            7,
            request,
            "request_target",
            &target(2, 443, text.as_bytes(), text.len() as u32),
            json!({"parent_event_id": start}),
        );
    }
}
/// The lifecycle shapes the Traffic model distinguishes, in one session.
pub(super) fn fixture() -> Store {
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    let context =
        json!({"tab_id": 3, "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let joined = merge(
        context.clone(),
        json!({"initiator_process_id": 41, "initiator_request_id": 10}),
    );
    // A renderer initiation joined to its browser loader, with a target.
    store.push(
        41,
        10,
        "request_initiated",
        b"GET api.example.test",
        json!({}),
    );
    let start = store.push(
        7,
        900,
        "request_started",
        b"GET api.example.test",
        merge(joined.clone(), json!({"resource_type": 13})),
    );
    store.push(
        7,
        900,
        "request_target",
        &target(2, 8443, b"/v1/items?page=2", 16),
        merge(joined.clone(), json!({"parent_event_id": start})),
    );
    store.push(
        7,
        900,
        "response_started",
        b"application/json; protocol=h2",
        merge(joined.clone(), json!({"status_code": 200})),
    );
    store.push(
        7,
        900,
        "request_completed",
        b"completed",
        merge(
            joined,
            json!({"status_code": 200, "encoded_data_length": "1234", "decoded_body_length": "4567"}),
        ),
    );
    // A navigation whose redirect replaces the captured target.
    let start = store.push(
        7,
        901,
        "request_started",
        b"GET www.example.test",
        context.clone(),
    );
    store.push(
        7,
        901,
        "request_target",
        &target(1, 0, &[b'a'; 120], 300),
        merge(context.clone(), json!({"parent_event_id": start})),
    );
    store.push(
        7,
        901,
        "request_redirected",
        b"GET cdn.example.test",
        merge(context.clone(), json!({"status_code": 302})),
    );
    store.push(
        7,
        901,
        "response_started",
        b"text/html; charset=utf-8",
        merge(context, json!({"status_code": 200})),
    );
    // A failure, an observation that ended, and a malformed target child.
    store.push(
        7,
        902,
        "request_started",
        b"POST pay.example.test",
        json!({"resource_type": 13, "tab_id": 4}),
    );
    store.push(
        7,
        902,
        "request_failed",
        b"net::ERR_FAILED",
        json!({"error_code": -2, "tab_id": 4}),
    );
    store.push(
        7,
        903,
        "request_started",
        b"GET slow.example.test",
        json!({"resource_type": 3}),
    );
    store.push(
        7,
        903,
        "request_failed",
        b"proxy_destroyed",
        json!({"error_code": -3}),
    );
    let start = store.push(
        7,
        904,
        "request_started",
        b"GET localhost:8080",
        json!({"resource_type": 4}),
    );
    let mut broken = target(0, 0, b"/x", 2);
    broken[13] = 0;
    store.push(
        7,
        904,
        "request_target",
        &broken,
        json!({"parent_event_id": start}),
    );
    // No start, no request ID, a path target, a long target, an unknown payload.
    store.push(
        7,
        905,
        "response_started",
        b"text/css",
        json!({"status_code": 404}),
    );
    store.push(7, 0, "request_completed", b"completed", json!({}));
    let start = store.push(
        7,
        906,
        "request_started",
        b"PUT files.example.test",
        json!({"resource_type": 2}),
    );
    store.push(
        7,
        906,
        "request_target",
        &target(0, 0, b"/upload/1", 9),
        json!({"parent_event_id": start}),
    );
    store.push(
        7,
        906,
        "request_completed",
        b"completed",
        json!({"status_code": 201}),
    );
    let start = store.push(
        7,
        907,
        "request_started",
        b"GET long.example.test",
        json!({"resource_type": 3}),
    );
    // Version 2: the whole target is retained as an artifact.
    let mut long = target(2, 0, &[b'b'; 130], 400);
    long[0] = 2;
    long[9] = 1;
    store.push(
        7,
        907,
        "request_target",
        &long,
        json!({"parent_event_id": start, "artifact_id": "77"}),
    );
    store.push(42, 11, "request_initiated", b"completed", json!({}));
    // A WebUI load only the renderer recorded.
    store.push(43, 12, "request_initiated", b"GET resources", json!({}));
    // Tab 3 subresources after its navigation: another site from the HTTP
    // cache, a service-worker start it served, a font by MIME and a prefetch
    // a Shields synthetic response answered.
    let tab = |extra: Value| merge(json!({"tab_id": 3}), extra);
    store.push(
        7,
        908,
        "request_started",
        b"GET tracker.other.test",
        tab(json!({"resource_type": 4})),
    );
    store.push(
        7,
        908,
        "response_started",
        b"image/gif; protocol=http/1.1",
        tab(json!({"status_code": 200, "flags": 2})),
    );
    store.push(
        7,
        908,
        "request_completed",
        b"completed",
        tab(json!({"encoded_data_length": "0", "decoded_body_length": "43"})),
    );
    store.push(
        7,
        909,
        "request_started",
        b"GET sw.example.test",
        tab(json!({"resource_type": 13, "flags": 4})),
    );
    store.push(
        7,
        909,
        "response_started",
        b"application/json; protocol=h3",
        tab(json!({"status_code": 200, "flags": 4})),
    );
    store.push(
        7,
        909,
        "request_completed",
        b"completed",
        tab(json!({"encoded_data_length": "-1", "decoded_body_length": "12"})),
    );
    store.push(
        7,
        910,
        "request_started",
        b"GET static.example.test",
        tab(json!({"resource_type": 6})),
    );
    store.push(
        7,
        910,
        "response_started",
        b"Font/WOFF2; protocol=unknown",
        tab(json!({"status_code": 304})),
    );
    store.push(
        7,
        910,
        "request_completed",
        b"completed",
        tab(json!({"encoded_data_length": "2048", "decoded_body_length": "20480"})),
    );
    store.push(
        7,
        911,
        "request_started",
        b"GET ads.example.test",
        tab(json!({"resource_type": 11})),
    );
    store.push(
        7,
        911,
        "response_started",
        b"synthetic_shields; text/javascript",
        tab(json!({"status_code": 200})),
    );
    store.push(
        7,
        911,
        "request_failed",
        b"failed",
        tab(json!({"error_code": -20, "encoded_data_length": "0", "decoded_body_length": "0"})),
    );
    store
}
/// Renderer starts with initiator stacks: a document script, a dedicated
/// worker's script and a service worker's loader
/// (protocol/native-network-v3.md, version 3 scope at byte 80).
pub(super) fn push_stack_rows(store: &mut Store) {
    for (request, state, thread, key) in
        [(20u64, 1u8, 1u8, 0u64), (21, 1, 2, 0x77), (22, 2, 4, 0x78)]
    {
        let initiated = store.push(
            41,
            request,
            "request_initiated",
            b"GET w.example.test",
            json!({}),
        );
        let mut stack = vec![0u8; 128];
        stack[0] = 3;
        stack[2] = 128;
        stack[4] = state;
        if state == 1 {
            stack[12] = 1;
            stack[8] = 1;
            stack[32] = 9;
            stack[64] = 1;
            stack[68] = 7;
        }
        stack[80] = thread;
        stack[88..96].copy_from_slice(&key.to_le_bytes());
        store.push(
            41,
            request,
            "request_initiator_stack",
            &stack,
            json!({"parent_event_id": initiated}),
        );
    }
}
pub(super) fn reuse(kind: u8, static_data: bool, host: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[..4].copy_from_slice(&[1, 0, 128, 0]);
    (bytes[4], bytes[5], bytes[6]) = (kind, u8::from(static_data), host.len() as u8);
    bytes[8..8 + host.len()].copy_from_slice(host);
    bytes
}
/// Rows only the renderer finishes (protocol/native-network-v3.md): a
/// `data:` load, memory-cache reuses and a service worker's failure.
pub(super) fn renderer_answered(store: &mut Store) {
    let class = |class: u8| json!({"scheme_class": class, "loader_kind": 16, "tab_id": 3});
    let start = store.push(51, 30, "request_initiated", b"GET ", class(5));
    store.push(
        51,
        30,
        "request_target",
        &target(0, 0, b"text/plain,hi", 13),
        json!({"parent_event_id": start, "tab_id": 3}),
    );
    store.push(
        51,
        30,
        "request_completed",
        b"completed",
        merge(
            class(5),
            json!({"status_code": 200, "decoded_body_length": "2", "loader_kind": 0}),
        ),
    );
    let reused = store.push(
        51,
        31,
        "memory_cache_reuse",
        &reuse(1, false, b"cdn.example.test"),
        merge(
            class(2),
            json!({"status_code": 200, "decoded_body_length": "5120"}),
        ),
    );
    store.push(
        51,
        31,
        "request_target",
        &target(2, 0, b"/logo.png?v=2", 13),
        json!({"parent_event_id": reused, "tab_id": 3}),
    );
    store.push(
        51,
        32,
        "memory_cache_reuse",
        &reuse(2, true, b""),
        merge(
            class(5),
            json!({"status_code": 200, "decoded_body_length": "40"}),
        ),
    );
    let start = store.push(
        51,
        33,
        "request_initiated",
        b"GET sw.example.test",
        class(2),
    );
    store.push(
        51,
        33,
        "request_target",
        &target(2, 0, b"/api?id=7", 9),
        json!({"parent_event_id": start, "tab_id": 3}),
    );
    store.push(
        51,
        33,
        "request_failed",
        b"failed",
        merge(
            class(2),
            json!({"error_code": -2, "flags": 4, "loader_kind": 0}),
        ),
    );
    // A race network request: the browser's attempt completed, but the
    // service worker answered the page with a network error.
    store.push(
        51,
        35,
        "request_initiated",
        b"GET race.example.test",
        class(2),
    );
    let raced = json!({"tab_id": 3, "initiator_process_id": 51, "initiator_request_id": 35,
        "browser_context_id_high": "5", "browser_context_id_low": "6"});
    store.push(
        7,
        935,
        "request_started",
        b"GET race.example.test",
        merge(
            raced.clone(),
            json!({"resource_type": 13, "scheme_class": 2, "loader_kind": 3}),
        ),
    );
    store.push(
        7,
        935,
        "response_started",
        b"application/json",
        merge(raced.clone(), json!({"status_code": 200})),
    );
    store.push(
        7,
        935,
        "request_completed",
        b"completed",
        merge(
            raced,
            json!({"status_code": 200, "decoded_body_length": "9"}),
        ),
    );
    store.push(
        51,
        35,
        "request_failed",
        b"failed",
        merge(
            class(2),
            json!({"error_code": -2, "flags": 4, "loader_kind": 0}),
        ),
    );
    // A service worker's end whose start slot was reused: the gap names the row.
    store.push(
        51,
        36,
        "request_initiated",
        b"GET lost.example.test",
        class(2),
    );
    store.push(
        51,
        0,
        "gap",
        b"service_worker_end_lost",
        json!({"initiator_process_id": 51, "initiator_request_id": 36, "frame_id": "0"}),
    );
    // An MHTML archive resource Blink decoded itself: finished, no HTTP status.
    store.push(
        51,
        37,
        "memory_cache_reuse",
        &reuse(1, true, b"archive.example.test"),
        merge(class(2), json!({"decoded_body_length": "64"})),
    );
}

/// A WebSocket that closed, one that was lost before a byte came, and one the
/// page's own policy refused, which only the renderer names.
pub(super) fn sockets(store: &mut Store) {
    let ws = json!({"scheme_class": 4});
    let host = b"GET socket.example.test";
    store.push(41, 50, "request_initiated", host, ws.clone());
    let joined = json!({"initiator_process_id": 41, "initiator_request_id": 50, "tab_id": 3,
        "browser_context_id_high": "5", "browser_context_id_low": "6"});
    let started = merge(
        merge(joined.clone(), ws.clone()),
        json!({"loader_kind": 12, "resource_type": 6}),
    );
    let first = 1u64 << 48;
    let start = store.push(7, first, "request_started", host, started);
    let child = merge(joined.clone(), json!({"parent_event_id": start}));
    let path = target(4, 0, b"/live", 5);
    store.push(7, first, "request_target", &path, child.clone());
    let answer = merge(joined.clone(), json!({"status_code": 101}));
    store.push(7, first, "response_started", b"", answer.clone());
    let mut opened = vec![1, 0, 128, 0, 8, 0, 101, 0];
    opened.resize(128, 0);
    store.push(7, first, "websocket_opened", &opened, child);
    let received = json!({"encoded_data_length": "120", "decoded_body_length": "340"});
    store.push(
        7,
        first,
        "request_completed",
        b"completed",
        merge(answer, received),
    );

    let lost = json!({"scheme_class": 3, "loader_kind": 12, "resource_type": 6});
    store.push(7, first + 1, "request_started", host, lost);
    let answer = json!({"status_code": 101});
    store.push(7, first + 1, "response_started", b"", answer);
    let end = json!({"status_code": 101, "error_code": -100});
    store.push(
        7,
        first + 1,
        "request_failed",
        b"net::ERR_CONNECTION_CLOSED",
        end,
    );

    store.push(41, 51, "request_initiated", host, ws.clone());
    let refused = merge(ws, json!({"error_code": -30}));
    store.push(
        41,
        51,
        "request_failed",
        b"content_security_policy",
        refused,
    );
}
