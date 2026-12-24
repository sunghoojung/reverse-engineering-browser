//! The store builder and page helpers the request index tests share, and the
//! Traffic parity golden `make request-index-check` runs.
use super::*;
use crate::app::Query;
use body_fixtures::{response_bodies, without_record};
use fixtures::{fixture, names, push_stack_rows, renderer_answered, sockets};
use std::{fs, io::Write};

mod blocked;
mod bodies;
mod body_fixtures;
mod fixtures;
mod lost_headers;
mod lost_starts;
mod preflights;
mod queries;
mod redirects;
mod rows;
mod starters;
mod stopped;
mod worker_answers;

struct Store {
    events: Vec<Value>,
    sequence: u64,
}
impl Store {
    fn push(
        &mut self,
        process: u64,
        request: u64,
        kind: &str,
        payload: &[u8],
        extra: Value,
    ) -> String {
        self.sequence += 1;
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":self.sequence.to_string(),
            "monotonic_time_ns":(1_000_000 * self.sequence).to_string(),"navigation_id":"0","frame_id":"9",
            "artifact_id":"0","parent_event_id":"0","request_id":request.to_string(),"process_id":process,
            "thread_id":1,"tab_id":0,"category":"network","type":kind,"flags":0,"status_code":0,"error_code":0,
            "encoded_data_length":"0","decoded_body_length":"0","resource_type":0,"initiator_process_id":0,
            "initiator_request_id":0,"payload_encoding":"hex","payload":hex::encode(payload),
            "payload_size":payload.len(),"payload_truncated":false});
        for (key, value) in extra.as_object().unwrap() {
            event[key] = value.clone();
        }
        self.events.push(event);
        self.sequence.to_string()
    }
    fn bytes(&self) -> Vec<u8> {
        self.events
            .iter()
            .flat_map(|event| {
                let mut line = serde_json::to_vec(event).unwrap();
                line.push(b'\n');
                line
            })
            .collect()
    }
}
fn merge(mut base: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn write(path: &Path, store: &Store) {
    fs::write(path, store.bytes()).unwrap();
}
/// Indexes the store to its end. A read folds new records for at most
/// `READ_FOLD` and answers from what is indexed, so a test that expects
/// an answer over the whole store catches up first instead of racing that
/// slice on a loaded machine.
fn catch_up(index: &mut RequestIndex) {
    index.refresh(Duration::from_secs(120)).unwrap();
    assert!(index.is_caught_up());
}
fn page(index: &mut RequestIndex, raw: &str) -> Value {
    catch_up(index);
    let query = RequestQuery::parse(&Query::new(raw), raw).unwrap();
    match index.respond(&query, None).unwrap() {
        Answer::Document(document, _) => document,
        Answer::Unchanged(_) => panic!("unexpected 304"),
    }
}
fn ids(document: &Value) -> Vec<String> {
    document["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect()
}

/// Golden for tools/check-request-index.mjs.
#[test]
#[ignore]
fn request_index_ui_parity_golden() {
    let output = std::env::var_os("REB_REQUEST_INDEX_GOLDEN").expect("REB_REQUEST_INDEX_GOLDEN");
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut store = fixture();
    push_stack_rows(&mut store);
    renderer_answered(&mut store);
    response_bodies(&mut store);
    without_record(&mut store);
    stopped::stopped(&mut store);
    stopped::saved(&mut store);
    stopped::left_in_place(&mut store);
    preflights::preflights(&mut store);
    worker_answers::worker_answers(&mut store);
    worker_answers::worker_redirects(&mut store);
    starters::starters(&mut store);
    blocked::blocked(&mut store);
    blocked::refused(&mut store);
    lost_headers::lost_headers(&mut store);
    redirects::redirects(&mut store);
    // A request a watch rule matched: the match is a child of its row.
    let initiated = store.push(
        41,
        30,
        "request_initiated",
        b"POST w.example.test",
        json!({}),
    );
    let mut matched = vec![1, 0, 128, 0, 2, 0x08];
    matched.resize(80, 0);
    matched.extend([3, 1]);
    matched.resize(128, 0);
    store.push(
        41,
        30,
        "request_watch_match",
        &matched,
        json!({"parent_event_id": initiated}),
    );
    // The renderer records one match per request; a second one, as a
    // replayed or merged store could hold, never replaces the first.
    matched[80] = 5;
    store.push(
        41,
        30,
        "request_watch_match",
        &matched,
        json!({"parent_event_id": initiated}),
    );
    // A request Shields refused; the fixture's row 910 is one it answered.
    store.push(
        41,
        31,
        "request_started",
        b"GET ads.example.test",
        json!({}),
    );
    store.push(
        41,
        31,
        "request_failed",
        b"blocked_by_shields",
        json!({"error_code": -20}),
    );
    sockets(&mut store);
    lost_starts::lost_starts(&mut store);
    names(&mut store);
    write(&path, &store);
    let mut index = RequestIndex::new(&path);
    let mut document = page(&mut index, "limit=500");
    let orders = [
        "name",
        "method",
        "type",
        "status",
        "time",
        "size",
        "initiator",
        "start",
        "protocol",
    ]
    .map(|sort| {
        (
            sort.to_owned(),
            json!({"asc": ids(&page(&mut index, &format!("limit=500&sort={sort}"))),
            "desc": ids(&page(&mut index, &format!("limit=500&sort={sort}&order=desc")))}),
        )
    });
    let searches = ["example", "200", "post", "failed", "8443/v1", "event"].map(|needle| {
        (
            needle.to_owned(),
            json!(ids(&page(&mut index, &format!("limit=500&q={needle}")))),
        )
    });
    let filters = [
        "q=domain:*.example.test",
        "q=domain:localhost",
        "q=-example",
        "q=method:post%20larger-than:1",
        "q=-status-code:200",
        "q=larger-than:1k",
        "q=mime-type:application/json",
        "q=example&invert=1",
        "q=get%20-cdn&invert=1&hide_internal=1",
        "failed=1",
        "third_party=1",
        "third_party=1&failed=1",
        "q=socket.example&hide_internal=1",
        "q=-larger-than:1",
        "hide_internal=1",
        "from_ns=5000000&to_ns=12000000",
        "q=example&from_ns=20000000&hide_internal=1",
    ]
    .map(|raw| {
        let answer = page(&mut index, &format!("limit=500&{raw}"));
        (
            raw.to_owned(),
            json!({"ids": ids(&answer), "sizes": answer["sizes"], "hidden_internal": answer["hidden_internal"],
                "headers_lost": answer["headers_lost"], "timeline": answer["timeline"]}),
        )
    });
    // The events as a row's store read delivers them to Traffic: a filtered
    // read, with each observation decoded beside its hex. The polling
    // window carries no decode; check-request-index.mjs reads those too.
    let mut events = store.events.clone();
    crate::event_query::annotate_events(&mut events);
    crate::debugger_observation::annotate(&mut events);
    // Rows that name their loader kind, as every current capture does.
    let tabs = document["facets"]["tabs"].as_array().unwrap();
    let pages: Vec<_> = tabs
        .iter()
        .filter(|tab| ["13", "14", "15"].contains(&tab["tab_id"].as_str().unwrap()))
        .map(|tab| json!([tab["tab_id"], tab["page"]]))
        .collect();
    let golden = json!({"pages": pages, "events": events, "rows": document["requests"].take(),
        "orders": orders.into_iter().collect::<serde_json::Map<_, _>>(),
        "searches": searches.into_iter().collect::<serde_json::Map<_, _>>(),
        "filters": filters.into_iter().collect::<serde_json::Map<_, _>>()});
    fs::write(output, serde_json::to_vec_pretty(&golden).unwrap()).unwrap();
}
