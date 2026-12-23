//! Segments that hold entries no reader takes, though the store has the bytes
//! the browser wrote.
use super::{
    made::{Writer, written},
    pages,
};
use crate::websocket::{
    log::{self, MESSAGE},
    read::{Hole, Item, Log},
    scan::{Filter, Scans},
    text::texts,
};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const WHOLE: u8 = 7;
const FIRST: u8 = 3;
const MIDDLE: u8 = 1;
const LAST: u8 = 5;

#[test]
fn a_damaged_or_newer_segment_is_read_as_far_as_it_says() {
    let mut segment = Writer::new(3, [1, 2]);
    segment.entry(MESSAGE, 1, WHOLE, 1, b"abc");
    segment.entry(99, 0, 1, 0, b"a kind of a later version");
    segment.entry(MESSAGE, 2, WHOLE, 2, b"defgh");
    assert_eq!(log::header(&segment.bytes), Some((3, [1, 2])));
    let read = |bytes: &[u8]| {
        let mut entries = log::Entries::new(bytes);
        let held: Vec<(u8, usize)> = entries.by_ref().map(|e| (e.kind, e.held)).collect();
        (held, entries.refused(), entries.whole())
    };
    let all = vec![(1, 3), (99, 25), (1, 5)];
    assert_eq!(read(&segment.bytes), (all.clone(), 0, true));
    // Cut inside the bytes of the last entry, then inside its head.
    let end = segment.bytes.len();
    let mut short = all.clone();
    short[2].1 = 2;
    assert_eq!(read(&segment.bytes[..end - 3]), (short, 0, false));
    assert_eq!(
        read(&segment.bytes[..end - 20]),
        (all[..2].to_vec(), 0, false)
    );
    // One that breaks a rule is passed over: bytes follow only when it says so.
    segment.refused(MESSAGE, 1, WHOLE, 2, b"not taken");
    segment.refused(MESSAGE, 1, WHOLE, 3, b"");
    let bare = segment.bytes.len() - 32;
    segment.bytes[bare + 3] &= !1;
    segment.bytes[bare + 24..bare + 32].copy_from_slice(&u64::MAX.to_le_bytes());
    segment.entry(MESSAGE, 1, WHOLE, 4, b"ij");
    let more: Vec<_> = all.iter().copied().chain([(1, 2)]).collect();
    assert_eq!(read(&segment.bytes), (more, 2, false));
    // A length no segment can have ends the walk where it stands.
    segment.bytes[bare + 3] |= 1;
    assert_eq!(read(&segment.bytes), (all.clone(), 1, false));
    let mut segment = segment.bytes[..end].to_vec();
    segment[end - 5 - 8..end - 5].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(read(&segment), (all, 0, false));
    assert_eq!(log::header(b"REBWSLOG"), None);
}

/// The places a filter finds, and how many messages it cannot answer for.
fn found(log: &mut Log<'_>, filter: &Filter) -> (Vec<(u64, u64)>, u64) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let never = AtomicBool::new(false);
    let found = Scans::default().find("store", log, filter, deadline, &never);
    let found = found.unwrap();
    (found.matches.from(0).collect(), found.unjudged)
}
fn text(text: &str) -> Filter {
    Filter {
        text: Some(text.into()),
        ..Filter::default()
    }
}

/// What stands behind a refused entry is read. The message the entry held is the
/// one that is missing, and a message it stood in is not called whole.
#[test]
fn what_follows_a_refused_entry_is_read_and_what_it_held_is_named() {
    let mut segment = Writer::new(0, [0, 0]);
    segment.entry(MESSAGE, 1, WHOLE, 0, b"zero");
    segment.entry(MESSAGE, 2, FIRST, 0, b"left ");
    segment.refused(MESSAGE, 1, WHOLE, 1, b"one");
    segment.entry(MESSAGE, 2, LAST, 0, b"right");
    segment.entry(MESSAGE, 1, WHOLE, 2, b"two");
    let bytes = segment.bytes.clone();
    let (session, connection, parts) = written(vec![segment]);
    let (root, never) = (session.artifacts(), AtomicBool::new(false));
    let mut log = Log::new(&root, connection, parts, &never);
    for limit in [10, 1, 2] {
        let items = pages(&mut log, limit);
        let [
            Item::Message(zero),
            Item::Message(cut),
            Item::Lost {
                position: 2,
                ranges,
                reason,
            },
            Item::Message(two),
        ] = &items[..]
        else {
            panic!("{items:?}");
        };
        assert_eq!((zero.number, two.number), (0, 2));
        assert_eq!(
            (ranges[0], ranges[1].1, reason.as_str()),
            ((1, 1), 0, "log_damaged")
        );
        assert_eq!(two.preview, b"two");
        assert_eq!(
            (cut.finished, cut.lost.as_deref()),
            (false, Some("log_damaged"))
        );
        assert_eq!((cut.wire, &cut.preview[..]), (None, &b"left "[..]));
    }
    assert_eq!(log.message(0, 1).unwrap().unwrap_err(), "log_damaged");
    assert_eq!(log.message(0, 2).unwrap().unwrap().position, 3);
    let cut = log.message(1, 0).unwrap().unwrap();
    let hole = Hole {
        offset: 5,
        length: None,
        reason: "log_damaged".into(),
    };
    assert_eq!(
        log.bytes(&cut, 0, 100).unwrap(),
        (b"left ".to_vec(), vec![hole])
    );

    let sent = Filter {
        direction: Some(0),
        ..Filter::default()
    };
    assert_eq!(found(&mut log, &sent), (vec![(0, 1), (2, 4)], 0));
    // The message sent as 1 and the received one can hold it.
    assert_eq!(found(&mut log, &text("two")), (vec![(3, 4)], 2));
    // No text is found over the place where a part is missing.
    assert_eq!(found(&mut log, &text("left right")), (vec![], 2));
    assert_eq!(found(&mut log, &text("right")), (vec![(1, 2)], 1));

    let texts: Vec<_> = texts(&bytes)
        .unwrap()
        .map(|t| t.bytes.into_owned())
        .collect();
    assert_eq!(texts, [&b"zero"[..], b"left ", b"right", b"two"]);
}

/// The same where a message runs on over segments and any part of it but the
/// first is refused.
#[test]
fn a_message_with_a_refused_part_in_a_later_segment_is_not_whole() {
    for refused in 1..4 {
        let mut first = Writer::new(0, [0, 0]);
        first.entry(MESSAGE, 2, FIRST, 0, b"aa");
        let mut second = Writer::new(1, [0, 1]);
        let mut third = Writer::new(2, [0, 1]);
        for (number, flags, writer) in [(1, MIDDLE, &mut second), (2, MIDDLE, &mut third)] {
            if number == refused {
                writer.refused(MESSAGE, 2, flags, 0, b"bb");
            } else {
                writer.entry(MESSAGE, 2, flags, 0, b"bb");
            }
        }
        if refused == 3 {
            third.refused(MESSAGE, 2, LAST, 0, b"cc");
        } else {
            third.entry(MESSAGE, 2, LAST, 0, b"cc");
        }
        third.entry(MESSAGE, 2, WHOLE, 1, b"next");
        let (session, connection, parts) = written(vec![first, second, third]);
        let (root, never) = (session.artifacts(), AtomicBool::new(false));
        let mut log = Log::new(&root, connection, parts, &never);
        let items = pages(&mut log, 10);
        let [Item::Message(cut), Item::Message(next)] = &items[..] else {
            panic!("{items:?}");
        };
        assert_eq!((next.number, next.lost.as_deref()), (1, None));
        let (bytes, holes) = log.bytes(cut, 0, 100).unwrap();
        assert_eq!(bytes.len() as u64, 2 * refused, "{refused}");
        assert_eq!(holes.len(), 1, "{refused}");
        assert_eq!((holes[0].offset, holes[0].length), (2 * refused, None));
        // A segment the message only runs through is known by its record.
        if refused > 1 {
            assert_eq!(
                (cut.finished, cut.lost.as_deref()),
                (false, Some("log_damaged"))
            );
        }
        let over = if refused == 1 {
            (vec![], 1)
        } else {
            (vec![(0, 1)], 0)
        };
        assert_eq!(found(&mut log, &text("ab")), over);
        assert_eq!(found(&mut log, &text("zz")), (vec![], 1));
    }
}

/// An end that was refused is not an end that never came.
#[test]
fn a_refused_end_is_not_said_to_be_missing_from_the_connection() {
    for damaged in [false, true] {
        let mut segment = Writer::new(0, [0, 0]);
        segment.entry(MESSAGE, 2, WHOLE, 0, b"text");
        if damaged {
            segment.refused(log::DROPPED, 0, 0, 0, b"");
        }
        let (session, mut connection, parts) = written(vec![segment]);
        connection.closed.as_mut().unwrap().closer = 1;
        let (root, never) = (session.artifacts(), AtomicBool::new(false));
        let mut log = Log::new(&root, connection, parts, &never);
        assert_eq!(log.endings().unwrap(), (vec![], !damaged));
    }
}
