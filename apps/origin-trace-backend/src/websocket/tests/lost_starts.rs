//! Connections of the recorded fixture whose start is no longer in the store,
//! as a full queue leaves them.
use super::*;
use crate::{app::Query, request_index::RequestQuery};

/// The session without the records of these types that a connection has.
fn without(kinds: &[&str]) -> Session {
    let session = Session::open("content");
    let path = session.root.path().join("events.jsonl");
    let store = std::fs::read_to_string(&path).unwrap();
    // One the page's own policy refused has only the page's records.
    let refused = |event: &Value| event["request_id"] == "9";
    let kept = store.lines().filter(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        !kinds.contains(&event["type"].as_str().unwrap()) || refused(&event)
    });
    let kept = kept.map(|line| format!("{line}\n")).collect::<String>();
    assert!(kept.len() < store.len());
    std::fs::write(path, kept).unwrap();
    session
}

#[test]
fn a_connection_keeps_its_row_and_messages_without_its_start() {
    let whole = Session::open("content");
    let started = ["request_started"].as_slice();
    let ends = [
        "request_started",
        "response_started",
        "request_completed",
        "request_failed",
    ];
    let page = [
        ends.as_slice(),
        &["request_initiated", "request_initiator_stack"],
    ]
    .concat();
    for lost in [started, &ends, &page] {
        let session = without(lost);
        let mut index = session.index();
        let counted = index.connection_facts().unwrap().connections;
        let raw = "type=socket&limit=500";
        let query = RequestQuery::parse(&Query::new(raw), raw).unwrap();
        let (rows, read) = index.export_rows(&query).unwrap();
        let epoch = read["epoch"].as_str().unwrap();
        let documents = index.export_documents(epoch, &rows).unwrap();
        let shown = |row: &&Value| row["socket"].is_object();
        let rows = documents.iter().filter(shown).count();
        assert_eq!((rows as u64, counted), (13, 13), "without {lost:?}");
        for truth in &session.truth {
            let name = truth["name"].as_str().unwrap();
            let (left, all) = (session.socket(name), whole.socket(name));
            assert_eq!(
                left.row["socket"], all.row["socket"],
                "{name} without {lost:?}"
            );
            assert_eq!(left.parts.len(), all.parts.len(), "{name}");
        }
    }
}
