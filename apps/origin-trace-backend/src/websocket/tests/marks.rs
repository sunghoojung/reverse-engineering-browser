//! Segments an `artifact_capture_failed` names and the list of stored artifacts
//! holds all the same: the list has the last word.
use super::*;
use crate::{
    app::Query,
    request_index::{Answer, RequestQuery},
};

/// The connection these records are of, and the artifacts `add_records` gives the
/// segments they name: three of one connection, with 3, 2 and 4 messages sent.
const REQUEST: u64 = (1 << 48) + 100;
const ARTIFACTS: [u64; 3] = [9001, 9002, 9003];

/// A mark for an artifact, written as the record with this number.
fn mark(session: &Session, artifact: u64, sequence: u64, reason: &str) {
    let path = session.root.path().join("events.jsonl");
    let mut store = std::fs::read_to_string(&path).unwrap();
    let mut event = store
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["type"] == "artifact_capture_failed")
        .unwrap();
    event["artifact_id"] = artifact.to_string().into();
    event["sequence_number"] = sequence.to_string().into();
    event["request_id"] = REQUEST.to_string().into();
    event["payload"] = hex::encode(reason).into();
    event["payload_size"] = reason.len().into();
    store.push_str(&format!("{event}\n"));
    std::fs::write(path, store).unwrap();
}

/// Puts an artifact in the list of stored ones, as the receiver does.
fn store_artifact(session: &Session, id: u64) {
    let path = session.artifacts().join("manifest.jsonl");
    let mut manifest = std::fs::read_to_string(&path).unwrap();
    let mut artifact: Value = manifest
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|artifact| artifact["kind"] == "websocket_messages")
        .unwrap();
    artifact["artifact_id"] = id.to_string().into();
    manifest.push_str(&format!("{artifact}\n"));
    std::fs::write(path, manifest).unwrap();
}

/// The connection's row among these.
fn own(rows: &[Value]) -> &Value {
    let request = REQUEST.to_string();
    let of_it = |row: &&Value| row["root"]["request_id"] == request;
    rows.iter().find(of_it).unwrap()
}

/// The connection's row of the request list and the tag of the answer, or None
/// while the answer is still the one `known` names.
fn row(index: &mut RequestIndex, known: Option<&str>) -> Option<(Value, String)> {
    let raw = "type=socket&limit=500";
    let query = RequestQuery::parse(&Query::new(raw), raw).unwrap();
    let (document, tag) = match index.respond(&query, known).unwrap() {
        Answer::Document(document, tag) => (document, tag),
        Answer::Unchanged(_) => return None,
    };
    let row = own(document["requests"].as_array().unwrap());
    Some((row["socket"].clone(), tag))
}

/// The browser counts a segment whose transfer failed before it wrote the
/// connection's end, and one that failed later is only marked. Both are lost until
/// the list of stored artifacts holds them, and no answer keeps its tag then.
/// What the browser counted besides, here one message of a segment it cut, stays.
#[test]
fn a_marked_segment_is_lost_until_the_list_of_stored_artifacts_holds_it() {
    let session = Session::open("content");
    let mut closed = closed_record(9);
    closed[16] = 3;
    closed[20] = 1;
    // Two of the second segment, and one that was cut.
    closed[48] = 3;
    add_records(
        &session,
        &[
            (REQUEST, "websocket_messages", segment_record(0, 3, 0, 3)),
            (REQUEST, "websocket_messages", segment_record(1, 2, 3, 2)),
            (REQUEST, "websocket_messages", segment_record(2, 4, 5, 4)),
            (REQUEST, "websocket_closed", closed),
        ],
    );
    let before_the_end = 99_999;
    mark(&session, ARTIFACTS[1], before_the_end, "io_error");
    mark(
        &session,
        ARTIFACTS[2],
        300_000,
        "capture_ended_before_acknowledgment",
    );
    store_artifact(&session, ARTIFACTS[0]);
    let mut index = session.index();
    let mut known: Option<String> = None;
    for (stored, lost, segments) in [
        (None, 7, 2),
        (Some(ARTIFACTS[2]), 3, 1),
        (Some(ARTIFACTS[1]), 1, 0),
    ] {
        if let Some(id) = stored {
            store_artifact(&session, id);
        }
        let (socket, tag) = row(&mut index, known.as_deref()).expect("an answer of its own");
        assert_eq!(socket["sent"]["lost"], lost, "{stored:?}");
        assert_eq!(socket["segments_not_stored"], segments, "{stored:?}");
        assert!(row(&mut index, Some(&tag)).is_none());
        known = Some(tag);

        let raw = "type=socket&limit=500";
        let query = RequestQuery::parse(&Query::new(raw), raw).unwrap();
        let mut fresh = session.index();
        let (rows, read) = fresh.export_rows(&query).unwrap();
        let exported = fresh
            .export_documents(read["epoch"].as_str().unwrap(), &rows)
            .unwrap();
        let entry = own(&exported);
        assert_eq!(entry["socket"], socket);
        let (_, parts) = fresh.connection_log(entry).unwrap().unwrap();
        let reasons: Vec<_> = parts.iter().map(|part| part.lost.as_deref()).collect();
        let second = (segments > 0).then_some("io_error");
        let third = (segments > 1).then_some("capture_ended_before_acknowledgment");
        assert_eq!(reasons, [None, second, third]);
        let asked = SocketQuery {
            session: session.session.clone(),
            request: REQUEST.to_string(),
            process: None,
        };
        let read = session.index().websocket(&asked).unwrap();
        assert_eq!(read.row["socket"], socket);
        let reasons: Vec<_> = read.parts.iter().map(|part| part.lost.as_deref()).collect();
        assert_eq!(reasons, [None, second, third]);
    }
}
