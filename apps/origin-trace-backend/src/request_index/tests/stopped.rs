//! Requests stopped after their response began, whose recorded lengths say
//! nothing, and navigations that put no page in their tab: saved to disk,
//! answered without one, or stopped before any answer.
use super::body_fixtures::body;
use super::*;

fn browser(tab: u64, extra: Value) -> Value {
    merge(
        json!({"tab_id": tab, "browser_context_id_high": "5", "browser_context_id_low": "6"}),
        extra,
    )
}

/// Each stopped shape, in tab 12: how it ended, its response's flags, its
/// `response_body` state and lengths, and the lengths its end recorded.
pub(super) fn stopped(store: &mut Store) {
    let cancelled: (&[u8], i64) = (b"failed", -3);
    let ended: (&[u8], i64) = (b"proxy_destroyed", -3);
    let shapes = [
        (1200, cancelled, 0, Some((5, 899, 899)), [0, 0]),
        (1201, cancelled, 0, None, [0, 0]),
        // Refused bodies: one counted as it passed, one not.
        (1202, cancelled, 0, Some((11, 700, 0)), [0, 0]),
        (1203, ended, 0, Some((11, 0, 0)), [0, 0]),
        // The HTTP cache answered, so the network carried nothing.
        (1204, cancelled, 2, Some((5, 10, 10)), [0, 0]),
        // The network service ended this one, so its lengths are the truth.
        (
            1205,
            (b"failed", -354),
            0,
            Some((4, 65536, 65536)),
            [65722, 65536],
        ),
    ];
    for (request, (payload, error), flags, kept, lengths) in shapes {
        let set = browser(12, json!({"resource_type": 13}));
        store.push(7, request, "request_started", b"GET stopped.test", set);
        let set = browser(12, json!({"status_code": 200, "flags": flags}));
        let mime = b"text/event-stream";
        let response = store.push(7, request, "response_started", mime, set);
        if let Some((state, length, captured)) = kept {
            let artifact = if captured == 0 { 0 } else { request };
            let set = json!({"parent_event_id": response, "artifact_id": artifact.to_string()});
            let record = body(state, length, captured, 0);
            store.push(7, request, "response_body", &record, browser(12, set));
        }
        let [transfer, decoded] = lengths.map(|length: u64| length.to_string());
        let set = json!({"error_code": error, "encoded_data_length": transfer,
            "decoded_body_length": decoded});
        store.push(7, request, "request_failed", payload, browser(12, set));
    }
    // Nothing had arrived before this one was cancelled, so zero is known.
    let set = browser(12, json!({"resource_type": 13}));
    store.push(7, 1206, "request_started", b"GET stopped.test", set);
    let set = browser(12, json!({"error_code": -3}));
    store.push(7, 1206, "request_failed", b"failed", set);
}

/// Two tabs' main-frame navigations: tab 13 ends with ones that were saved to
/// disk, tab 14 with a PDF its viewer shows. A fetch follows in each.
pub(super) fn saved(store: &mut Store) {
    let mut request = 1210;
    let mut push = |tab: u64, host: &str, kind: u64, resource: u64, mime: &str| {
        let set = json!({"resource_type": resource, "loader_kind": kind});
        let start = format!("GET {host}");
        let set = browser(tab, set);
        store.push(7, request, "request_started", start.as_bytes(), set);
        if !mime.is_empty() {
            let set = browser(tab, json!({"status_code": 200}));
            store.push(7, request, "response_started", mime.as_bytes(), set);
        }
        request += 1;
    };
    push(13, "shown.test", 1, 0, "text/html; protocol=h2");
    // `<a download>`, then links to a zip and a CSV file.
    push(13, "files.test", 2, 0, "text/plain");
    push(13, "files.test", 1, 0, "application/zip");
    push(13, "files.test", 1, 0, "text/csv");
    push(13, "files.test", 1, 0, "model/gltf-binary");
    push(13, "shown.test", 3, 4, "image/gif");
    push(14, "shown.test", 1, 0, "text/html");
    push(14, "papers.test", 1, 0, "application/pdf");
    // A fetch is saved nowhere, and is Wasm by its MIME type.
    push(14, "shown.test", 3, 13, "application/wasm; charset=binary");
    // Unanswered yet: the page its tab is about to show.
    push(15, "shown.test", 1, 0, "text/html");
    push(15, "slow.test", 1, 0, "");
}

/// Main-frame navigations answered with a status or ended with an error. Tab 16
/// stays on its first page; tab 17 shows the error page of a host not found.
pub(super) fn left_in_place(store: &mut Store) {
    let shapes = [
        (16, "stays.test", 200, 0),
        (16, "beacon.test", 204, 0),
        (16, "form.test", 205, -3),
        (16, "stopped.test", 0, -3),
        (17, "stays.test", 200, 0),
        (17, "missing.test", 0, -105),
    ];
    for (request, (tab, host, status, error)) in (1230..).zip(shapes) {
        let set = browser(tab, json!({"loader_kind": 1}));
        let start = format!("GET {host}");
        store.push(7, request, "request_started", start.as_bytes(), set);
        if status != 0 {
            let set = browser(tab, json!({"status_code": status}));
            let mime: &[u8] = if status == 200 { b"text/html" } else { b"" };
            store.push(7, request, "response_started", mime, set);
        }
        if error != 0 {
            let set = browser(tab, json!({"error_code": error}));
            store.push(7, request, "request_failed", b"failed", set);
        }
    }
}

pub(super) fn store(fill: impl Fn(&mut Store)) -> (tempfile::TempDir, RequestIndex) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = Store {
        events: Vec::new(),
        sequence: 0,
    };
    fill(&mut store);
    write(&path, &store);
    let index = RequestIndex::new(&path);
    (root, index)
}

#[test]
fn a_stopped_request_has_the_sizes_that_are_known() {
    let (_root, mut index) = store(stopped);
    let sizes = |answer: &Value| {
        let rows = answer["requests"].as_array().unwrap();
        rows.iter()
            .map(|row| json!([row["transfer_size"], row["resource_size"]]))
            .collect::<Vec<_>>()
    };
    let answer = page(&mut index, "limit=50");
    assert_eq!(
        json!(sizes(&answer)),
        json!([
            [null, 899],
            [null, null],
            [null, 700],
            [null, null],
            [0, 10],
            [65722, 65536],
            [0, 0]
        ])
    );
    assert_eq!(
        answer["sizes"],
        json!({"transferred": 65722, "resources": 899 + 700 + 10 + 65536,
            "transferred_unknown": 4, "resources_unknown": 2})
    );
    // A size that is not known sorts last either way and is never compared.
    let transfers = |answer: Value| {
        let rows = answer["requests"].as_array().unwrap();
        json!(
            rows.iter()
                .map(|row| &row["transfer_size"])
                .collect::<Vec<_>>()
        )
    };
    for (order, expected) in [
        ("asc", json!([0, 0, 65722, null, null, null, null])),
        ("desc", json!([65722, 0, 0, null, null, null, null])),
    ] {
        let answer = page(&mut index, &format!("limit=50&sort=size&order={order}"));
        assert_eq!(transfers(answer), expected, "{order}");
    }
    let smaller = page(&mut index, "limit=50&q=-larger-than:1k");
    let larger = page(&mut index, "limit=50&q=larger-than:1k");
    assert_eq!(
        (&smaller["matching"], &larger["matching"]),
        (&json!(6), &json!(1))
    );
}

#[test]
fn a_tab_is_named_by_the_page_it_shows_and_not_a_download() {
    let (_root, mut index) = store(saved);
    let answer = page(&mut index, "limit=50");
    let pages: Vec<_> = answer["facets"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| (tab["tab_id"].as_str().unwrap(), tab["page"].as_str()))
        .collect();
    assert_eq!(
        pages,
        [
            ("13", Some("shown.test")),
            ("14", Some("papers.test")),
            ("15", Some("slow.test"))
        ]
    );
    let documents: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["main_frame"] == true)
        .map(|row| row["ordinal"].as_u64().unwrap())
        .collect();
    assert_eq!(documents, [0, 6, 7, 9, 10]);
    assert_eq!(answer["requests"][8]["type"], "wasm");
    // The page a tab shows also decides what is third-party in it.
    assert_eq!(page(&mut index, "third_party=1&tab_id=13")["matching"], 4);
    assert_eq!(page(&mut index, "third_party=1&tab_id=14")["matching"], 1);
}

#[test]
fn a_navigation_that_puts_no_page_in_its_tab_does_not_name_it() {
    let (_root, mut index) = store(left_in_place);
    let answer = page(&mut index, "limit=50");
    let tabs = answer["facets"]["tabs"].as_array().unwrap();
    let pages: Vec<_> = tabs
        .iter()
        .map(|tab| (tab["tab_id"].as_str().unwrap(), tab["page"].as_str()))
        .collect();
    assert_eq!(
        pages,
        [("16", Some("stays.test")), ("17", Some("missing.test"))]
    );
    let rows = answer["requests"].as_array().unwrap();
    let documents: Vec<_> = rows.iter().map(|row| row["main_frame"] == true).collect();
    assert_eq!(documents, [true, false, false, false, true, true]);
}
