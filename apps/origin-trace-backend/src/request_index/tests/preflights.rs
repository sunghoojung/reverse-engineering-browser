//! CORS preflights: rows of their own, tied to the request each was sent for
//! (protocol/native-network-v3.md "CORS preflights").
use super::*;

/// The namespace the browser numbers them in.
const PREFLIGHT: u64 = 1 << 52;

/// A request a page's script sent after its preflight was answered, one the
/// server refused, one the browser started twice, whose preflight names the
/// second start, and a preflight whose asking request the store never held.
pub(super) fn preflights(store: &mut Store) {
    let tab = |extra: Value| {
        merge(
            json!({"tab_id": 18, "browser_context_id_high": "5", "browser_context_id_low": "6"}),
            extra,
        )
    };
    let mut asking = |request: u64| {
        let set = json!({"tab_id": 18, "loader_kind": 16});
        store.push(52, request, "request_initiated", b"PUT ask.test", set);
        let set = json!({"resource_type": 13, "loader_kind": 3, "scheme_class": 2,
            "initiator_process_id": 52, "initiator_request_id": request});
        let request = 1240 + request;
        (
            request,
            store.push(7, request, "request_started", b"PUT ask.test", tab(set)),
        )
    };
    let (allowed, allowed_start) = asking(1);
    let (refused, refused_start) = asking(2);
    let (twice, _) = asking(3);
    let set = json!({"resource_type": 13, "loader_kind": 3, "scheme_class": 2,
        "initiator_process_id": 52, "initiator_request_id": 3});
    let second_start = store.push(7, twice, "request_started", b"PUT ask.test", tab(set));
    for (id, parent) in [
        (1, allowed_start.as_str()),
        (2, &refused_start),
        (3, "999999"),
        (4, &second_start),
    ] {
        let set = json!({"resource_type": 13, "loader_kind": 11, "scheme_class": 2,
            "parent_event_id": parent});
        let id = PREFLIGHT + id;
        store.push(7, id, "request_started", b"OPTIONS ask.test", tab(set));
    }
    for (id, status) in [(1, 204), (2, 403), (4, 204)] {
        let set = tab(json!({"status_code": status}));
        let id = PREFLIGHT + id;
        store.push(7, id, "response_started", b"; protocol=h2", set);
        let set = tab(json!({"encoded_data_length": "120"}));
        store.push(7, id, "request_completed", b"completed", set);
    }
    let set = tab(json!({"error_code": -102}));
    store.push(7, PREFLIGHT + 3, "request_failed", b"failed", set);
    let set = tab(json!({"status_code": 200}));
    store.push(7, allowed, "response_started", b"application/json", set);
    store.push(
        7,
        allowed,
        "request_completed",
        b"completed",
        tab(json!({})),
    );
    let set = tab(json!({"error_code": -2}));
    store.push(7, refused, "request_failed", b"failed", set);
}

#[test]
fn a_preflight_has_a_row_tied_to_the_request_it_was_sent_for() {
    let (_root, mut index) = stopped::store(preflights);
    let answer = page(&mut index, "limit=50");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            json!([
                row["method"],
                row["status"],
                row["initiator"],
                row["response_body"]["case"],
                row["preflight_for"]["id"],
                row["preflights"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|sent| json!([sent["method"], sent["status"]]))
                    .collect::<Vec<_>>(),
            ])
        })
        .collect();
    let id = |at: usize| answer["requests"][at]["id"].clone();
    assert_eq!(
        json!(rows),
        json!([
            [
                "PUT",
                200,
                "renderer",
                "no_record",
                null,
                [["OPTIONS", 204]]
            ],
            [
                "PUT",
                "failed",
                "renderer",
                "failed_before_response",
                null,
                [["OPTIONS", 403]]
            ],
            [
                "PUT",
                "pending",
                "renderer",
                "pending",
                null,
                [["OPTIONS", 204]]
            ],
            ["OPTIONS", 204, "preflight", "preflight", id(0), []],
            ["OPTIONS", 403, "preflight", "preflight", id(1), []],
            [
                "OPTIONS",
                "failed",
                "preflight",
                "failed_before_response",
                null,
                []
            ],
            ["OPTIONS", 204, "preflight", "preflight", id(2), []],
        ])
    );
    let found = page(&mut index, "limit=50&q=method:options");
    assert_eq!(found["matching"], 4);
}

/// A preflight carries its document's resource type, and is never that document.
#[test]
fn a_preflight_of_a_document_request_does_not_name_its_tab() {
    let (_root, mut index) = stopped::store(|store| {
        let set = json!({"tab_id": 18, "loader_kind": 1});
        let start = store.push(7, 1, "request_started", b"GET page.test", set);
        let set = json!({"tab_id": 18, "loader_kind": 11, "parent_event_id": start});
        let host = b"OPTIONS other.test";
        store.push(7, PREFLIGHT + 1, "request_started", host, set);
    });
    let answer = page(&mut index, "limit=50");
    assert_eq!(answer["requests"][0]["main_frame"], true);
    assert_eq!(answer["requests"][1]["main_frame"], false);
    assert_eq!(answer["facets"]["tabs"][0]["page"], "page.test");
}
