//! A message whose last part never came.
use super::{
    made::{Writer, written},
    pages,
};
use crate::websocket::{
    document,
    log::MESSAGE,
    read::{Item, Log},
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

const FIRST: u8 = 3;
const MIDDLE: u8 = 1;

/// Two messages without an end: a received one over two segments, and a sent one
/// of which no byte came. `cut` is whether the capture ended inside the second
/// segment.
fn missing(over: bool, cut: bool, kept: bool) -> Vec<serde_json::Value> {
    let mut first = Writer::new(0, [0, 0]);
    first.entry(MESSAGE, 2, FIRST, 0, b"some ");
    let mut second = Writer::new(1, [0, 1]);
    second.entry(MESSAGE, 2, MIDDLE, 0, b"of it");
    second.entry(MESSAGE, 1, FIRST, 0, b"");
    if !kept {
        // What the log of a session without content has instead of the bytes.
        for (writer, places) in [
            (&mut first, &[(32, 5)][..]),
            (&mut second, &[(32, 5), (64, 0)]),
        ] {
            for (at, held) in places {
                writer.bytes[at + 3] &= !1;
                writer.bytes.drain(at + 32..at + 32 + held);
            }
        }
    }
    let (session, mut connection, mut parts) = written(vec![first, second]);
    parts[1].cut = cut;
    if !over {
        connection.closed = None;
    }
    let (root, never) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, connection, parts, &never);
    let items = pages(&mut log, 10);
    let told: Vec<_> = items.iter().map(document::item).collect();
    for (item, told) in items.iter().zip(&told) {
        let Item::Message(message) = item else {
            panic!("{item:?}")
        };
        assert_eq!(told["complete"], false);
        assert_eq!(told["length"], if message.direction == 1 { 10 } else { 0 });
        // One message alone reads as it does in the list.
        let alone = log.message(message.direction, message.number);
        let alone = document::message(&alone.unwrap().unwrap());
        assert_eq!(alone["missing"], told["missing"]);
    }
    told.iter().map(|told| told["missing"].clone()).collect()
}

/// While the connection goes on the rest may still come. Once nothing more does,
/// the answer says that this is all, whether or not it has the bytes.
#[test]
fn a_message_without_an_end_is_unfinished_once_nothing_more_comes() {
    assert_eq!(missing(false, false, true), [json!(null), json!(null)]);
    for kept in [true, false] {
        let told = missing(true, false, kept);
        assert_eq!(told, [json!("unfinished"), json!("unfinished")]);
    }
    // Where the store lacks the end of the log, that is why.
    let told = missing(true, true, true);
    assert_eq!(told, [json!("captured_cut"), json!("captured_cut")]);
}
