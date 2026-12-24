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

/// Redirects a service worker answered with and nothing followed. The renderer's
/// end says so, whether or not the browser kept the answer, and whatever a
/// network attempt that raced the worker got.
pub(super) fn worker_redirects(store: &mut Store) {
    let ask = |store: &mut Store, request: u64| {
        let set = json!({"tab_id": 20, "loader_kind": 16, "scheme_class": 2});
        store.push(53, request, "request_initiated", b"GET moved.test", set);
    };
    let link = |request: u64, extra: Value| {
        merge(
            json!({"tab_id": 20, "initiator_process_id": 53, "initiator_request_id": request}),
            extra,
        )
    };
    let answer = |store: &mut Store, request: u64| {
        let set = link(request, json!({"status_code": 302, "flags": 4}));
        let mime = b"text/javascript";
        store.push(7, ANSWER + request, "response_started", mime, set)
    };
    let end = |store: &mut Store, request: u64, error: i64| {
        let set = json!({"tab_id": 20, "status_code": 302, "flags": 4, "error_code": error});
        let payload = b"failed; redirect_not_followed";
        store.push(53, request, "request_failed", payload, set);
    };
    ask(store, 11);
    let made = answer(store, 11);
    let set = link(11, json!({"parent_event_id": made}));
    store.push(7, ANSWER + 11, "response_body", &body(8, 0, 0, 0), set);
    end(store, 11, -3);
    // A session without contents keeps no body record, of a script either.
    ask(store, 12);
    end(store, 12, -3);
    answer(store, 12);
    // The answer was lost.
    ask(store, 13);
    end(store, 13, -3);
    // One redirect too many.
    ask(store, 14);
    answer(store, 14);
    end(store, 14, -310);
    // The network attempt was redirected too, and elsewhere.
    ask(store, 15);
    let raced = |extra: Value| {
        let context = json!({"browser_context_id_high": "5", "browser_context_id_low": "6"});
        link(15, merge(context, extra))
    };
    let set = raced(json!({"resource_type": 13, "scheme_class": 2}));
    store.push(7, 1265, "request_started", b"GET moved.test", set);
    let set = raced(json!({"status_code": 307}));
    store.push(7, 1265, "request_redirected", b"GET other.test", set);
    end(store, 15, -3);
}

#[test]
fn a_redirect_a_service_worker_answered_with_is_the_response_of_its_row() {
    let (_root, mut index) = stopped::store(worker_redirects);
    let answer = page(&mut index, "limit=50");
    let rows: Vec<_> = answer["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            assert_eq!(
                row["unfollowed_redirect"],
                json!({"path": null, "url_truncated": false})
            );
            assert_eq!(row["from_service_worker"], true);
            json!([
                row["status"],
                row["failed"],
                row["error_code"],
                row["race_network"],
                row["response_body"]["case"],
            ])
        })
        .collect();
    assert_eq!(
        json!(rows),
        json!([
            [302, false, -3, false, "redirected"],
            [302, false, -3, false, "redirected"],
            [302, false, -3, false, "redirected"],
            [302, true, -310, false, "redirected"],
            [302, false, -3, true, "redirected"],
        ])
    );
}

/// Renderers and the browser count their requests apart, so one number can be
/// several requests: the browser's own is meant, and of others none is chosen.
#[test]
fn an_answer_is_named_for_one_request_only() {
    let context = json!({"browser_context_id_high": "5", "browser_context_id_low": "6"});
    let link = |process: u64, request: u64, extra: Value| {
        merge(
            json!({"initiator_process_id": process, "initiator_request_id": request}),
            extra,
        )
    };
    let ask = |store: &mut Store, process: u64, request: u64| {
        let set = json!({"tab_id": 19, "loader_kind": 16, "scheme_class": 2});
        store.push(process, request, "request_initiated", b"GET made.test", set);
    };
    let sent = |store: &mut Store, browser: u64, process: u64, request: u64| {
        let set = json!({"resource_type": 13, "scheme_class": 2, "loader_kind": 3});
        let set = link(process, request, merge(context.clone(), set));
        store.push(7, browser, "request_started", b"GET made.test", set);
    };
    let ordinary = |store: &mut Store, browser: u64, process: u64, request: u64| {
        ask(store, process, request);
        sent(store, browser, process, request);
        let set = link(
            process,
            request,
            merge(context.clone(), json!({"status_code": 200})),
        );
        store.push(7, browser, "response_started", b"text/plain", set.clone());
        store.push(7, browser, "request_completed", b"completed", set);
    };
    let answered = |store: &mut Store, number: u64, process: u64, request: u64| {
        let set = json!({"status_code": 200, "flags": 4});
        let answer = link(process, request, set.clone());
        store.push(
            7,
            ANSWER + number,
            "response_started",
            b"text/plain",
            answer,
        );
        store.push(process, request, "request_completed", b"completed", set);
    };
    let of = |fill: &dyn Fn(&mut Store), request: &str| {
        let (_root, mut index) = stopped::store(fill);
        index.service_worker_answer("1", request).unwrap()
    };
    let first = Some((7, (ANSWER + 1).to_string()));

    // A race the worker won is the browser's request 30 and renderer 9's 44.
    let race = |store: &mut Store| {
        ask(store, 9, 44);
        sent(store, 30, 9, 44);
        answered(store, 1, 9, 44);
    };
    assert_eq!(of(&race, "44"), first);
    assert_eq!(of(&race, "30"), first);
    assert_eq!(of(&race, &(ANSWER + 1).to_string()), None);
    // The browser's own request 44 is another one, which no worker answered.
    let beside = |store: &mut Store| {
        race(store);
        ordinary(store, 44, 9, 45);
    };
    assert_eq!(of(&beside, "44"), None);
    assert_eq!(of(&beside, "30"), first);
    // Two renderers have a request 44, and a worker answered one of them or both.
    let one = |store: &mut Store| {
        ask(store, 9, 44);
        answered(store, 1, 9, 44);
        ordinary(store, 60, 12, 44);
    };
    assert_eq!(of(&one, "44"), None);
    let both = |store: &mut Store| {
        ask(store, 9, 44);
        answered(store, 1, 9, 44);
        ask(store, 12, 44);
        answered(store, 2, 12, 44);
    };
    assert_eq!(of(&both, "44"), None);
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
