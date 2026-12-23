//! What a service worker answered, on the row of the request it answered
//! (protocol/native-network-v3.md "What a service worker answers").
use super::body_fixtures::body;
use super::*;

/// The namespace the browser numbers them in.
const ANSWER: u64 = (1 << 52) + (1 << 51);

/// A body and a script a worker made, one whose session keeps no bodies, and
/// one a network attempt raced: the worker's answer is the row's, whichever
/// record came last. One whose start was dropped is one row all the same.
pub(super) fn worker_answers(store: &mut Store) {
    let ask = |store: &mut Store, request: u64| {
        let set = json!({"tab_id": 19, "loader_kind": 16, "scheme_class": 2});
        store.push(53, request, "request_initiated", b"GET made.test", set);
    };
    let link = |request: u64, extra: Value| {
        merge(
            json!({"tab_id": 19, "initiator_process_id": 53, "initiator_request_id": request}),
            extra,
        )
    };
    let answer = |store: &mut Store, request: u64, mime: &[u8]| {
        let set = link(request, json!({"status_code": 200, "flags": 4}));
        store.push(7, ANSWER + request, "response_started", mime, set)
    };
    let bytes = |store: &mut Store, id: u64, request: u64, parent: &str, artifact: u64| {
        let set = json!({"parent_event_id": parent, "artifact_id": artifact.to_string()});
        store.push(
            7,
            id,
            "response_body",
            &body(1, 18, 18, 0),
            link(request, set),
        );
    };
    let end = |store: &mut Store, request: u64| {
        let set =
            json!({"tab_id": 19, "status_code": 200, "flags": 4, "decoded_body_length": "18"});
        store.push(53, request, "request_completed", b"completed", set);
    };
    ask(store, 1);
    let made = answer(store, 1, b"application/json");
    end(store, 1);
    bytes(store, ANSWER + 1, 1, &made, 601);
    ask(store, 2);
    answer(store, 2, b"text/javascript");
    end(store, 2);
    ask(store, 3);
    answer(store, 3, b"text/plain");
    end(store, 3);
    // The race: the network's answer arrives after the worker's.
    ask(store, 4);
    let raced = |extra: Value| {
        let context = json!({"browser_context_id_high": "5", "browser_context_id_low": "6"});
        link(4, merge(context, extra))
    };
    let set = raced(json!({"resource_type": 13, "scheme_class": 2}));
    store.push(7, 1260, "request_started", b"GET made.test", set);
    let made = answer(store, 4, b"text/plain");
    bytes(store, ANSWER + 4, 4, &made, 602);
    let set = raced(json!({"status_code": 200}));
    let late = store.push(7, 1260, "response_started", b"text/html; protocol=h2", set);
    bytes(store, 1260, 4, &late, 603);
    end(store, 4);
    // Two whose start was dropped: the answer names the renderer's request, so
    // the renderer's end is on its row, whichever of them came first.
    answer(store, 5, b"text/plain");
    end(store, 5);
    end(store, 6);
    answer(store, 6, b"text/plain");
}

#[test]
fn a_service_workers_answer_is_the_response_of_the_row_it_answered() {
    let (_root, mut index) = stopped::store(worker_answers);
    let answer = page(&mut index, "limit=50");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            json!([
                row["status"],
                row["type"],
                row["mime_type"],
                row["protocol"],
                row["from_service_worker"],
                row["race_network"],
                row["response_body"]["case"],
                row["response_body"]["artifact_id"],
            ])
        })
        .collect();
    assert_eq!(
        json!(rows),
        json!([
            [
                200,
                "other",
                "application/json",
                null,
                true,
                false,
                "captured",
                "601"
            ],
            [
                200,
                "js",
                "text/javascript",
                null,
                true,
                false,
                "source_artifact",
                null
            ],
            [
                200,
                "other",
                "text/plain",
                null,
                true,
                false,
                "no_record",
                null
            ],
            [
                200,
                "xhr",
                "text/plain",
                null,
                true,
                true,
                "captured",
                "602"
            ],
            [
                200,
                "other",
                "text/plain",
                null,
                true,
                false,
                "no_record",
                null
            ],
            [
                200,
                "other",
                "text/plain",
                null,
                true,
                false,
                "no_record",
                null
            ],
        ])
    );
}

/// An export walks the store once for many rows, so it has to know beforehand
/// which records a row has under the answer's number.
#[test]
fn an_export_looks_for_the_answer_with_its_request() {
    let (_root, mut index) = stopped::store(worker_answers);
    let query = RequestQuery::parse_export(&Query::new(""), "", &[]).unwrap();
    let (rows, read) = index.export_rows(&query).unwrap();
    let epoch = read["epoch"].as_str().unwrap();
    for (row, asked) in rows.iter().zip([1, 2, 3, 4]) {
        let found = index.export_requests(epoch, &[*row]).unwrap();
        let ids: Vec<u64> = found.iter().map(|of| of.request).collect();
        // The row the race made has the browser's number of the attempt.
        let root = if asked == 4 { 1260 } else { asked };
        assert_eq!(ids, [root, ANSWER + asked]);
        assert_eq!(
            (found[0].first, found[0].end),
            (found[1].first, found[1].end)
        );
    }
}
