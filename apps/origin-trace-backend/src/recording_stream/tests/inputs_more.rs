//! Outside input records of more than 255 words, and the layouts of the
//! contract's second edition: `host_more`, the `Map`, `Set`, regular
//! expression and boxed primitive entities, the hole run, `host_buffer`
//! reason 10, `host_callback` kinds 16 and 17, `host_read` kind 11 and
//! `host_write` kind 18.
//!
//! Every stream is written by hand from the contract's tables: a record's
//! words are cut into pieces of 255 here, never by the reader's own code.
use super::{
    cases::host,
    files::{Disk, StreamSpec},
    inputs::{
        FALSE, HOLE, NULL, S, TRUE, UNDEF, attrs, cell, descriptor, double, error_of_case, int,
        not_kept, obj, read, short, whole_verdict,
    },
    reader::{open, whole},
    reference::World,
};
use crate::recording_stream::{build::BuildReport, error::Reason, verify::Verdict};
use std::time::Duration;

/// `host_more`.
const MORE: u8 = 0x3d;
const CALL: u8 = 0x32;
const SLOTS: u8 = 0x31;

/// Writes a record of any size as the contract has it: the first 255 words in
/// the record and each next 255 in a `host_more` that names its kind. Returns
/// the word of the record.
fn put(s: &mut S, kind: u8, payload: u64, words: &[u64]) -> u64 {
    put_between(s, kind, payload, words, false)
}

/// As `put`, with a checkpoint record between the pieces when `checkpoints`.
fn put_between(s: &mut S, kind: u8, payload: u64, words: &[u64], checkpoints: bool) -> u64 {
    let mut pieces = words.chunks(255);
    let at = s.rec(kind, payload, &[pieces.next().unwrap_or(&[])]);
    for piece in pieces {
        if checkpoints {
            s.w.checkpoint();
        }
        s.rec(MORE, kind as u64, &[piece]);
    }
    at
}

/// A stream with the callback entity 1, which serves call kind 2.
fn with_callback() -> S {
    let mut s = S::new();
    s.entity(12, 0, short(b"cb"), &[int(2)]);
    s
}

fn call_words(count: u64, cells: &[u64]) -> Vec<u64> {
    let mut words = vec![UNDEF, UNDEF, count];
    words.extend_from_slice(cells);
    words
}

fn ints(n: u64) -> Vec<u64> {
    (0..n).map(|k| int(k as i64)).collect()
}

fn held(v: &Verdict) {
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "held", "{:#?}", v.inputs);
    assert_eq!(v.inputs.marked, 0);
}

fn read_as(words: Vec<u64>, state: &'static str) -> (Verdict, BuildReport) {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, state)], true);
    let reader = open(&disk, 1);
    let report = reader.build(None).unwrap();
    (reader.verdict(None).unwrap(), report)
}

/// The stream as a killed producer leaves it: no `stream_end`, and the word it
/// was storing, V8's empty branch word, last.
fn killed(s: S) -> Vec<u64> {
    let mut words = s.w.finish();
    words.push(1);
    words
}

// Joining ///////////////////////////////////////////////////////////////////

/// A call of 1000 arguments is 1003 words: four pieces, three of them
/// `host_more`. The count is the count of the whole record.
#[test]
fn a_record_continued_more_than_once_is_joined() {
    let mut s = with_callback();
    let at = put(&mut s, CALL, 2 << 42 | 1, &call_words(1000, &ints(1000)));
    s.ret(0, 1, &[&[UNDEF]]);
    let v = whole_verdict(s.words());
    held(&v);
    assert_eq!(v.outside_inputs.crossings, 1);
    // The entity, four pieces and the return.
    assert_eq!(v.outside_inputs.records, 6);
    assert_eq!(v.outside_inputs.open_crossings, 0);
    assert_eq!(
        (3 + 1000usize).div_ceil(255),
        4,
        "the record stands at {at}"
    );
}

/// A record of exactly 255 words is one record: nothing says it goes on, and
/// the next record is not read as its continuation.
#[test]
fn a_record_of_exactly_255_words_ends_there() {
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &call_words(252, &ints(252)));
    s.ret(0, 1, &[&[UNDEF]]);
    // And one that fills its piece and is continued by one word.
    put(&mut s, CALL, 2 << 42 | 1, &call_words(253, &ints(253)));
    s.ret(0, 1, &[&[UNDEF]]);
    let v = whole_verdict(s.words());
    held(&v);
    assert_eq!(
        (v.outside_inputs.crossings, v.outside_inputs.records),
        (2, 6)
    );
}

/// The two words of a `double` cell stand across a piece boundary when the
/// first piece ends with the tag. Whole in the first piece, split by the
/// boundary, and first in the second piece all read the same.
#[test]
fn a_double_cell_may_stand_across_two_pieces() {
    for leading in [249u64, 250, 251, 252] {
        let mut s = with_callback();
        let mut cells = ints(leading);
        cells.extend(double(1.5));
        cells.extend(ints(10));
        let count = leading + 1 + 10;
        // The tag is the 255th word of the record when 251 integers lead.
        let words = call_words(count, &cells);
        assert_eq!(words[254] == double(1.5)[0], leading == 251);
        put(&mut s, CALL, 2 << 42 | 1, &words);
        s.ret(0, 1, &[&[UNDEF]]);
        let v = whole_verdict(s.words());
        held(&v);
        assert_eq!(v.outside_inputs.records, 4, "{leading} integers lead");
    }
    // The bits are the next word and nothing else: a piece that stops after
    // the tag and is not continued is a record that ends inside a cell.
    let mut s = with_callback();
    let mut words = call_words(252, &ints(251));
    words.push(double(1.5)[0]);
    assert_eq!(words.len(), 255);
    let at = put(&mut s, CALL, 2 << 42 | 1, &words);
    let end = s.ret(0, 1, &[&[UNDEF]]);
    let (reason, word) = error_of_case(s.words(), "a double cut in two");
    assert_eq!(reason, Reason::BadWord);
    assert_eq!(
        word, end,
        "the record at {at} is refused where the next stands"
    );
}

/// A string cell of a later piece may name a blob defined after the first
/// piece, and a checkpoint, a time record or the words of a blob may stand
/// between pieces: the contract skips records of other kinds there. A cell
/// still names only what the stream defined before the piece that holds it.
#[test]
fn records_of_other_kinds_stand_between_pieces() {
    let mut s = with_callback();
    let first = call_words(300, &ints(252));
    assert_eq!(first.len(), 255);
    s.rec(CALL, 2 << 42 | 1, &[&first]);
    s.w.checkpoint();
    s.w.record(0x02, 0, &[7]);
    let late = s.string1(b"defined after the first piece");
    let mut rest = vec![late];
    rest.extend(ints(300 - 252 - 1));
    s.rec(MORE, CALL as u64, &[&rest]);
    s.ret(0, 1, &[&[UNDEF]]);
    held(&whole_verdict(s.words()));

    // A cell names a blob the stream defines after the piece that holds it.
    let mut s = with_callback();
    let next = s.w.blob(5, b"x") + 1;
    let mut cells = ints(251);
    cells.push(cell(8, next));
    let at = put(&mut s, CALL, 2 << 42 | 1, &call_words(252, &cells));
    assert_eq!(s.w.blob(5, b"y"), next);
    s.ret(0, 1, &[&[UNDEF]]);
    let (reason, word) = error_of_case(s.words(), "a blob that is not defined yet");
    assert_eq!(reason, Reason::Undefined);
    assert!(word >= at, "{word} {at}");
}

/// A record other than a `host_more` that follows a full piece ends the
/// record: the piece of 255 words was all of it.
#[test]
fn the_next_record_ends_a_full_piece() {
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &call_words(252, &ints(252)));
    s.ret(0, 1, &[&[UNDEF]]);
    put(&mut s, 0x34, 1, &call_words(252, &ints(252)));
    s.rec(0x35, 0, &[&[UNDEF]]);
    held(&whole_verdict(s.words()));
}

// The kinds that continue /////////////////////////////////////////////////////

/// The items of a `host_slots` record stand in pieces: the elements of an
/// array with runs of holes, the entries of a `Map`, the items of a `Set`
/// and the properties of an object with attributes, each at every alignment
/// of the pieces to the items.
#[test]
fn slots_are_read_across_pieces_whatever_the_alignment() {
    for lead in 0..4u64 {
        // An array of 2000 elements and runs of holes between them.
        let mut s = with_callback();
        let array = s.entity(4, 0, UNDEF, &[]);
        let mut words = vec![0];
        words.extend(vec![TRUE; lead as usize]);
        for k in 0..300u64 {
            words.push(int(k as i64));
            words.push(HOLE | (k % 7 + 1));
            words.extend(double(k as f64));
        }
        put(&mut s, SLOTS, array, &words);
        held(&whole_verdict(s.words()));

        // A `Map`: keys and values of every kind, so that a pair stands across
        // pieces for some alignment.
        let mut s = with_callback();
        let key = s.entity(3, 0, UNDEF, &[]);
        let map = s.entity(13, 0, short(b"Map"), &[]);
        let mut words = vec![0];
        for k in 0..200u64 {
            if k < lead {
                words.extend(double(k as f64));
            } else {
                words.push(obj(3, key));
            }
            words.push(if k % 3 == 0 { NULL } else { int(k as i64) });
        }
        put(&mut s, SLOTS, map, &words);
        held(&whole_verdict(s.words()));

        // A `Set`.
        let mut s = with_callback();
        let set = s.entity(14, 0, short(b"Set"), &[]);
        let mut words = vec![0];
        for k in 0..400u64 {
            if k % 5 < lead % 5 {
                words.extend(double(k as f64));
            } else {
                words.push(int(k as i64));
            }
        }
        put(&mut s, SLOTS, set, &words);
        held(&whole_verdict(s.words()));

        // Properties: key and value, with the attributes before the key.
        let mut s = with_callback();
        let object = s.entity(3, 0, short(b"Object"), &[]);
        let mut words = vec![0];
        for k in 0..250u64 {
            if k % 3 == lead % 3 {
                words.push(attrs(1 + k % 7));
            }
            words.push(short(format!("k{}", k % 100).as_bytes()));
            words.push(int(k as i64));
        }
        put(&mut s, SLOTS, object, &words);
        held(&whole_verdict(s.words()));
    }
}

/// A group goes on across pieces: a cell of a later piece may name an entity
/// that the group defines after the `host_slots` record.
#[test]
fn a_group_goes_on_across_pieces_and_names_what_it_defines_later() {
    let mut s = with_callback();
    let array = s.entity(4, 0, UNDEF, &[]);
    let mut words = vec![0];
    words.extend(ints(300));
    words.push(obj(3, array + 1));
    put(&mut s, SLOTS, array, &words);
    let later = s.entity(3, 0, UNDEF, &[]);
    assert_eq!(later, array + 1);
    held(&whole_verdict(s.words()));

    // The entity the cell names is never defined.
    let mut s = with_callback();
    let array = s.entity(4, 0, UNDEF, &[]);
    let mut words = vec![0];
    words.extend(ints(300));
    words.push(obj(3, array + 5));
    put(&mut s, SLOTS, array, &words);
    s.ret(0, 1, &[&[UNDEF]]);
    let (reason, _) = error_of_case(s.words(), "an entity that is not defined");
    assert_eq!(reason, Reason::Undefined);
}

/// A dynamic import with more attributes than a record can hold (the old
/// bound was 127) and a module resolution with a long attributes array, each
/// with what stands after the list in a later piece.
#[test]
fn callbacks_with_long_lists_are_read_across_pieces() {
    for attributes in [127u64, 128, 200, 400] {
        let mut s = S::new();
        let mut words = vec![short(b"main"), short(b"./x"), int(0), attributes];
        for k in 0..attributes {
            words.push(short(format!("k{k}").as_bytes()));
            words.push(short(format!("v{k}").as_bytes()));
        }
        words.push(UNDEF);
        put(&mut s, 0x38, 3, &words);
        held(&whole_verdict(s.words()));
    }
    for attributes in [100u64, 247, 248, 249, 250, 600] {
        let mut s = S::new();
        let mut words = vec![int(1), int(0), int(0), short(b"./y"), attributes];
        words.extend(ints(attributes));
        words.push(int(-1));
        put(&mut s, 0x38, 14, &words);
        held(&whole_verdict(s.words()));
    }
}

// The rules ///////////////////////////////////////////////////////////////////

/// Every rule the contract gives a `host_more`, broken one way at a time:
/// the stream is refused at the record that breaks it.
#[test]
fn a_host_more_that_breaks_a_rule_is_refused_where_it_stands() {
    type Case = (&'static str, Box<dyn Fn(&mut S) -> u64>);
    let full = |s: &mut S| {
        // A call of 300 arguments, whose first piece has 255 words.
        let words = call_words(300, &ints(300));
        s.rec(CALL, 2 << 42 | 1, &[&words[..255]]);
    };
    let cases: Vec<Case> = vec![
        (
            "a host_more that follows nothing",
            Box::new(|s| s.rec(MORE, CALL as u64, &[&[int(1)]])),
        ),
        (
            "a host_more after a record of another kind",
            Box::new(move |s| {
                full(s);
                s.ret(0, 1, &[&[UNDEF]]);
                s.rec(MORE, CALL as u64, &[&[int(1)]])
            }),
        ),
        (
            "a host_more that names another kind than the record before it",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, 0x34, &[&[int(1)]])
            }),
        ),
        (
            "a host_more after a record that is not a multiple of 255 words",
            Box::new(|s| {
                let words = call_words(300, &ints(251));
                assert_eq!(words.len(), 254);
                s.rec(CALL, 2 << 42 | 1, &[&words]);
                s.rec(MORE, CALL as u64, &[&[int(1)]])
            }),
        ),
        (
            "a host_more after a host_more that is not full",
            Box::new(|s| {
                let words = call_words(1000, &ints(1000));
                s.rec(CALL, 2 << 42 | 1, &[&words[..255]]);
                s.rec(MORE, CALL as u64, &[&words[255..300]]);
                s.rec(MORE, CALL as u64, &[&words[300..400]])
            }),
        ),
        (
            "a host_more that names a payload bit its layout reserves",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, 0x100 | CALL as u64, &[&[int(1)]])
            }),
        ),
        (
            "a host_more that continues a kind no outside input has",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, MORE as u64, &[&[int(1)]])
            }),
        ),
        (
            "a host_more that continues a kind that is not an outside input",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, 0x2f, &[&[int(1)]])
            }),
        ),
        (
            "a host_more of no words",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, CALL as u64, &[&[]])
            }),
        ),
        (
            "a host_more after a layout that has everything it counts",
            Box::new(|s| {
                let words = call_words(252, &ints(252));
                s.rec(CALL, 2 << 42 | 1, &[&words]);
                s.rec(MORE, CALL as u64, &[&[int(1)]])
            }),
        ),
        (
            "a host_more with more cells than the record counts",
            Box::new(|s| {
                let words = call_words(260, &ints(260));
                s.rec(CALL, 2 << 42 | 1, &[&words[..255]]);
                s.rec(MORE, CALL as u64, &[&words[255..], &[int(1), int(2)]])
            }),
        ),
        (
            "a host_more with a cell the layout refuses",
            Box::new(move |s| {
                full(s);
                s.rec(MORE, CALL as u64, &[&[HOLE]])
            }),
        ),
    ];
    for (what, make) in cases {
        let mut s = with_callback();
        let at = make(&mut s);
        let (reason, word) = error_of_case(s.words(), what);
        assert!(
            matches!(reason, Reason::BadWord),
            "{what}: {reason:?} at word {word}"
        );
        assert!(
            word >= at && word <= at + 260,
            "{what}: the error stands at word {word}, the record at {at}"
        );
    }
}

/// Where the error stands: at the `host_more` that has no predecessor, not at
/// the end of the stream.
#[test]
fn an_orphan_host_more_is_named_by_its_word() {
    let mut s = with_callback();
    let at = s.rec(MORE, CALL as u64, &[&[int(1)]]);
    let (reason, word) = error_of_case(s.words(), "an orphan");
    assert_eq!((reason, word), (Reason::BadWord, at));
}

/// A call out of Wasm code between the pieces is a decision: the record
/// before it is whole and nothing continues it.
#[test]
fn a_decision_between_pieces_ends_the_record() {
    for after_the_call_out in [false, true] {
        let mut w = World::new();
        w.w.words[4] = 7;
        let m = w.module(
            1,
            &[
                super::asm::Asm::new().call(0).call(0),
                super::asm::Asm::new().const_(1).if_().end(),
            ],
            0,
        );
        w.instance(
            m,
            vec![host(move |w, _, n| {
                let words = call_words(300, &ints(300));
                if n == 1 {
                    w.w.record(0x30, 1, &[descriptor(12, 0, 2), short(b"cb"), int(2)]);
                    w.w.record(CALL, 2 << 42 | 1, &words[..255]);
                    if !after_the_call_out {
                        w.w.record(MORE, CALL as u64, &words[255..]);
                        w.w.record(0x33, 1, &[UNDEF]);
                    }
                } else if after_the_call_out {
                    // The Wasm code called out again: that is a decision.
                    w.w.record(MORE, CALL as u64, &words[255..]);
                    w.w.record(0x33, 1, &[UNDEF]);
                }
                Ok(())
            })],
        );
        let _ = w.call_export(1, 1);
        let (words, _) = w.finish();
        if after_the_call_out {
            let (reason, _) = error_of_case(words, "a host_more after a call out");
            assert_eq!(reason, Reason::BadWord);
        } else {
            let (v, report) = read(words);
            assert!(report.error.is_none(), "{:?}", report.error);
            assert_eq!(v.outside_inputs.records, 4, "{v:#?}");
        }
    }
}

// What a record that ends short means ////////////////////////////////////////

/// A counted list that ends before its count is a value the recording could
/// have kept and did not (mark 3), whether the record is one piece or
/// several, and the stream is whole in its control flow.
#[test]
fn a_continued_record_that_holds_fewer_cells_than_it_counts_is_a_mark() {
    // The last piece is not full.
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &call_words(1000, &ints(700)));
    s.ret(0, 1, &[&[UNDEF]]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(v.inputs.marks_by_reason.too_many, 1);
    assert_eq!(v.outside_inputs.values_lost, 1);

    // The last piece is full, and the next record is where the lack shows.
    let words = call_words(1000, &ints(507));
    assert_eq!(words.len(), 510);
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &words);
    let ret = s.ret(0, 1, &[&[UNDEF]]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.marks_by_reason.too_many, 1);
    assert_eq!(v.inputs.first_mark, Some((ret, 3)));

    // The stream ends right after: the record is the last, and the end of
    // the stream is where the lack shows.
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &words);
    let end = s.w.next_index();
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.inputs.marks_by_reason.too_many, 1);
    assert_eq!(v.inputs.first_mark, Some((end, 3)));
}

/// What the layout needs and the record lacks, beyond a counted list, is
/// damage: a key with no value, an answer that is not there.
#[test]
fn a_continued_record_that_ends_in_the_middle_of_a_pair_is_refused() {
    // A `Map` whose first piece ends after a key.
    let mut s = with_callback();
    let map = s.entity(13, 0, UNDEF, &[]);
    // The index, 126 entries and a key that is a double: the piece ends after
    // the second word of the key, with no value.
    let mut words = vec![0];
    words.extend(ints(252));
    words.extend(double(9.0));
    assert_eq!(words.len(), 255);
    put(&mut s, SLOTS, map, &words);
    s.ret(0, 1, &[&[UNDEF]]);
    let (reason, _) = error_of_case(s.words(), "a Map entry with no value");
    assert_eq!(reason, Reason::BadWord);

    // The same, with the value in the next piece.
    let mut s = with_callback();
    let map = s.entity(13, 0, UNDEF, &[]);
    words.push(int(10));
    put(&mut s, SLOTS, map, &words);
    held(&whole_verdict(s.words()));

    // A module resolution whose list fills the first piece and whose answer
    // never comes.
    let mut s = S::new();
    let mut words = vec![int(1), int(0), int(0), short(b"./y"), 250];
    words.extend(ints(250));
    assert_eq!(words.len(), 255);
    put(&mut s, 0x38, 14, &words);
    let end = s.rec(0x3a, 1, &[&[short(b"x")]]);
    let (reason, word) = error_of_case(s.words(), "an answer that is missing");
    assert_eq!((reason, word), (Reason::BadWord, end));
}

/// The stream ends after a first piece that needs more words: the record is
/// cut, as one that names more words than the stream holds is.
#[test]
fn a_continuation_cut_off_at_the_end_of_the_stream() {
    // The first piece is whole and the producer died before the next.
    let mut s = with_callback();
    let at = put(&mut s, CALL, 2 << 42 | 1, &call_words(1000, &ints(252)));
    let (v, report) = read_as(killed(s), "producer_gone");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.cut_at, Some(at), "{v:#?}");
    assert!(v.whole, "{v:#?}");

    // The producer did not die, so the stream ends inside a record.
    let mut s = with_callback();
    let at = put(&mut s, CALL, 2 << 42 | 1, &call_words(1000, &ints(252)));
    let (v, _) = read_as(s.w.finish(), "ended");
    assert!(!v.whole, "{v:#?}");
    let failure = v.first_failure.as_ref().unwrap();
    assert_eq!((failure.condition, failure.word), (4, Some(at)), "{v:#?}");

    // The second piece is cut: its header names words the stream lacks.
    let mut s = with_callback();
    let words = call_words(1000, &ints(1000));
    s.rec(CALL, 2 << 42 | 1, &[&words[..255]]);
    let more = s.w.next_index();
    s.rec(MORE, CALL as u64, &[&words[255..510]]);
    let mut stream = killed(s);
    stream.truncate(more as usize + 100);
    stream.push(1);
    let (v, report) = read_as(stream, "producer_gone");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.cut_at, Some(more), "{v:#?}");
    assert!(v.whole, "{v:#?}");

    // A first piece that needs nothing more has nothing to be cut off from:
    // the contract has no way to say that a record of 255 words goes on.
    let mut s = with_callback();
    put(&mut s, CALL, 2 << 42 | 1, &call_words(252, &ints(252)));
    let (v, report) = read_as(killed(s), "producer_gone");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.cut_at, None, "{v:#?}");
}

/// A checkpoint between two pieces carries the open record with it: a walk in
/// slices of no time ends where a single build does, and the index agrees.
#[test]
fn an_index_in_slices_keeps_an_open_record() {
    let mut s = with_callback();
    let map = s.entity(13, 0, UNDEF, &[]);
    let mut words = vec![0];
    for k in 0..900u64 {
        if k % 50 == 0 {
            words.extend(double(k as f64));
        } else {
            words.push(int(k as i64));
        }
        words.push(obj(13, map));
    }
    put_between(&mut s, SLOTS, map, &words, true);
    for _ in 0..20 {
        put_between(
            &mut s,
            CALL,
            2 << 42 | 1,
            &call_words(700, &ints(700)),
            true,
        );
        s.ret(0, 1, &[&[UNDEF]]);
    }
    let words = s.words();
    let (disk_one, one) = whole(words.clone());
    let wanted = {
        let report = one.build(None).unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        one.verdict(None).unwrap()
    };
    held(&wanted);
    let (disk_two, sliced) = whole(words);
    let mut calls = 0;
    loop {
        let report = sliced.build(Some(Duration::ZERO)).unwrap();
        calls += 1;
        assert!(report.error.is_none(), "{:?}", report.error);
        if report.reached_end || calls > 100_000 {
            break;
        }
    }
    assert!(calls > 100, "{calls} slices");
    let got = sliced.verdict(None).unwrap();
    assert_eq!(got.inputs, wanted.inputs);
    assert_eq!(got.outside_inputs, wanted.outside_inputs);
    assert_eq!(got.outside_inputs.crossings, 20);
    drop((disk_one, disk_two));
}

// The layouts /////////////////////////////////////////////////////////////////

/// The entities of the second edition: a `Map` and a `Set` (whose kind, 13, is
/// also the tag of a `not kept` cell, which the raw descriptor is not), a
/// regular expression and a boxed primitive.
#[test]
fn the_new_entity_kinds_are_read() {
    let mut s = with_callback();
    let big = s.big(true, &[1, 2, 3]);
    // A raw descriptor of kind 13 is no `not kept` cell: nothing is marked.
    let map = s.entity(13, 0, short(b"Map"), &[]);
    let set = s.entity(14, 0x20, short(b"Set"), &[]);
    let regexp = s.entity(
        15,
        0,
        short(b"RegExp"),
        &[short(b"a+b"), short(b"gi"), int(3)],
    );
    let regexp_odd = s.entity(15, 0, UNDEF, &[short(b"x"), short(b""), NULL]);
    let number = s.entity(16, 0, short(b"Number"), &[int(5)]);
    let double_box = s.entity(16, 0, short(b"Number"), &[double(2.5)[0], double(2.5)[1]]);
    let string = s.entity(16, 0, short(b"String"), &[short(b"boxed")]);
    let boolean = s.entity(16, 0, short(b"Boolean"), &[FALSE]);
    let symbol = s.entity(11, 0, short(b"sym"), &[]);
    let symbol_box = s.entity(16, 0, short(b"Symbol"), &[obj(11, symbol)]);
    let big_box = s.entity(16, 0, short(b"BigInt"), &[big]);
    // The cells of a later record may name them.
    let names: Vec<u64> = [
        (13, map),
        (14, set),
        (15, regexp),
        (15, regexp_odd),
        (16, number),
        (16, double_box),
        (16, string),
        (16, boolean),
        (16, symbol_box),
        (16, big_box),
    ]
    .iter()
    .map(|(k, n)| obj(*k, *n))
    .collect();
    s.call(2, 1, &[&[UNDEF, UNDEF, names.len() as u64], &names]);
    s.ret(0, 1, &[&[obj(13, map)]]);
    let v = whole_verdict(s.words());
    held(&v);
    assert_eq!(v.outside_inputs.entities, 12);
    assert_eq!(v.outside_inputs.values_lost, 0);
}

/// The layouts are exact: a regular expression has three cells and a boxed
/// primitive one.
#[test]
fn the_new_entity_kinds_have_their_layout_and_no_other() {
    type Case = (&'static str, Vec<u64>, u8);
    let cases: Vec<Case> = vec![
        ("a Map with an extra word", vec![int(1)], 13),
        ("a Set with an extra word", vec![int(1)], 14),
        ("a regular expression with no cells", vec![], 15),
        (
            "a regular expression with two cells",
            vec![short(b"a"), short(b"g")],
            15,
        ),
        (
            "a regular expression whose source is not a string",
            vec![int(1), short(b"g"), int(0)],
            15,
        ),
        (
            "a regular expression whose flags are not a string",
            vec![short(b"a"), UNDEF, int(0)],
            15,
        ),
        (
            "a regular expression with a fourth cell",
            vec![short(b"a"), short(b"g"), int(0), int(0)],
            15,
        ),
        ("a boxed primitive with no value", vec![], 16),
        ("a boxed primitive with two cells", vec![int(1), int(2)], 16),
        ("a boxed primitive that holds a hole", vec![HOLE], 16),
    ];
    for (what, extra, kind) in cases {
        let mut s = with_callback();
        s.entity(kind, 0, UNDEF, &extra);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    // An object cell names kinds 1 to 16 and no other.
    let mut s = with_callback();
    s.call(2, 1, &[&[UNDEF, UNDEF, 1, obj(17, 1)]]);
    s.ret(0, 1, &[&[UNDEF]]);
    let (reason, _) = error_of_case(s.words(), "an object of entity kind 17");
    assert_eq!(reason, Reason::BadWord);
}

/// A run of holes is one cell of 1 to 2^32 - 1 elements, 0 reads as 1, and an
/// array of any length costs what it holds.
#[test]
fn a_hole_run_is_one_cell() {
    let mut s = with_callback();
    let array = s.entity(4, 0, UNDEF, &[]);
    let words = [
        0,
        int(1),
        HOLE | 1,
        HOLE | 5,
        HOLE, // 0 is read as 1
        HOLE | 0xffff_ffff,
        int(2),
    ];
    s.rec(SLOTS, array, &[&words]);
    // The next piece of the same array says where it goes on.
    s.rec(SLOTS, array, &[&[0xffff_ffff + 8, int(3)]]);
    held(&whole_verdict(s.words()));

    // A run longer than an array can be, and a hole where only a value can
    // stand.
    for (what, words, kind) in [
        ("a run of 2^32 holes", vec![0, HOLE | (1 << 32)], 4),
        (
            "a run with data in the high bits",
            vec![0, HOLE | (1 << 55)],
            4,
        ),
        ("a hole in a Set", vec![0, HOLE | 2], 14),
        (
            "a hole as the key of a Map entry",
            vec![0, HOLE | 2, int(1)],
            13,
        ),
        (
            "a hole as the value of a property",
            vec![0, short(b"k"), HOLE],
            3,
        ),
    ] {
        let mut s = with_callback();
        let entity = s.entity(kind, 0, UNDEF, &[]);
        s.rec(SLOTS, entity, &[&words]);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    // Nor in the arguments of a call.
    let mut s = with_callback();
    s.call(2, 1, &[&[UNDEF, UNDEF, 1, HOLE | 3]]);
    s.ret(0, 1, &[&[UNDEF]]);
    let (reason, _) = error_of_case(s.words(), "a hole as an argument");
    assert_eq!(reason, Reason::BadWord);
}

/// `host_buffer` names reason 10, a range the stream does not watch, and
/// no `not kept` cell does.
#[test]
fn a_buffer_range_that_is_not_watched_is_a_mark_of_reason_10() {
    let mut s = S::new();
    let buffer = s.entity(6, 0, UNDEF, &[]);
    s.rec(0x36, 2 << 42 | buffer, &[&[0, 1 << 20, 10]]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(v.inputs.marks_by_reason.not_watched, 1);
    assert_eq!(v.inputs.marked, 1);
    assert_eq!(v.inputs.first_mark.map(|m| m.1), Some(10));
    assert!(
        v.inputs.reasons[0].contains("1 not_watched"),
        "{:?}",
        v.inputs.reasons
    );
    // It is a range that is not watched, not a value that was lost.
    assert_eq!(v.outside_inputs.values_lost, 0);

    for (what, words) in [
        (
            "a not kept cell of reason 10",
            vec![UNDEF, UNDEF, 1, not_kept(10, 0)],
        ),
        (
            "a not kept cell of reason 11",
            vec![UNDEF, UNDEF, 1, not_kept(11, 0)],
        ),
    ] {
        let mut s = with_callback();
        s.call(2, 1, &[&words]);
        s.ret(0, 1, &[&[UNDEF]]);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    let mut s = S::new();
    let buffer = s.entity(6, 0, UNDEF, &[]);
    s.rec(0x36, 2 << 42 | buffer, &[&[0, 8, 11]]);
    let (reason, _) = error_of_case(s.words(), "a buffer reason 11");
    assert_eq!(reason, Reason::BadWord);
}

/// `host_callback` kinds 16 and 17.
#[test]
fn the_new_callback_kinds_are_read() {
    let mut s = S::new();
    let host_object = s.entity(1, 0x0a, short(b"Doc"), &[]);
    s.rec(0x38, 16, &[&[obj(1, host_object), int(1)]]);
    s.rec(0x38, 16, &[&[obj(1, host_object), int(0)]]);
    s.rec(0x38, 17, &[&[int(1 << 30), int(1 << 29), int(1 << 31)]]);
    held(&whole_verdict(s.words()));

    for (what, kind, words) in [
        ("an access check of no object", 16, vec![int(1), int(1)]),
        ("an access check with no answer", 16, vec![obj(1, 1)]),
        (
            "an access check with a boolean answer",
            16,
            vec![obj(1, 1), TRUE],
        ),
        (
            "near the heap limit with two cells",
            17,
            vec![int(1), int(2)],
        ),
        (
            "near the heap limit with four cells",
            17,
            vec![int(1), int(2), int(3), int(4)],
        ),
    ] {
        let mut s = S::new();
        s.entity(1, 0, UNDEF, &[]);
        s.rec(0x38, kind, &[&words]);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
}

/// `host_read` kind 11 counts the crossings the recorder dropped, and kind 7
/// is the mark of shared memory.
#[test]
fn dropped_crossings_and_shared_memory_are_marks_of_the_inputs() {
    let mut s = S::new();
    let buffer = s.entity(6, 1, UNDEF, &[]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    held(&v);
    let _ = buffer;

    let mut s = S::new();
    s.rec(0x39, 11, &[&[3]]);
    let second = s.rec(0x39, 11, &[&[4]]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(v.inputs.crossings_dropped, 7);
    assert_eq!(v.inputs.marked, 0);
    assert!(
        v.inputs.reasons[0].contains("7 crossings were dropped"),
        "{:?}",
        v.inputs.reasons
    );
    assert!(second > 0);

    for (what, payload, words) in [
        ("a drop count with a flag", 11 | 1 << 8, vec![1]),
        ("a drop count with no number", 11, vec![]),
        ("a drop count with two words", 11, vec![1, 2]),
    ] {
        let mut s = S::new();
        s.rec(0x39, payload, &[&words]);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    // A kind after the last one is counted and shown, as any new kind is.
    let mut s = S::new();
    s.rec(0x39, 12, &[&[1]]);
    let (v, _) = read(s.words());
    assert_eq!(v.unknown_records, 1, "{v:#?}");
}

/// `host_write` kind 18: the buffer that was detached and, when the embedder
/// gave one, the detach key.
#[test]
fn a_detach_is_a_write_of_kind_18() {
    let mut s = S::new();
    let buffer = s.entity(6, 0x04, UNDEF, &[]);
    let symbol = s.entity(11, 0, short(b"key"), &[]);
    s.rec(0x3b, 18, &[&[obj(6, buffer)]]);
    s.rec(0x3b, 18, &[&[obj(6, buffer), short(b"key")]]);
    s.rec(0x3b, 18, &[&[obj(6, buffer), int(7)]]);
    s.rec(0x3b, 18, &[&[obj(6, buffer), obj(11, symbol)]]);
    held(&whole_verdict(s.words()));
    for (what, words) in [
        ("a detach with no buffer", vec![]),
        ("a detach of an integer", vec![int(1)]),
        (
            "a detach key that is a double",
            vec![obj(6, buffer), double(1.0)[0], double(1.0)[1]],
        ),
        ("a detach key that is not a key", vec![obj(6, buffer), TRUE]),
        (
            "a detach with two keys",
            vec![obj(6, buffer), short(b"a"), short(b"b")],
        ),
    ] {
        let mut s = S::new();
        s.entity(6, 0x04, UNDEF, &[]);
        s.rec(0x3b, 18, &[&words]);
        let (reason, _) = error_of_case(s.words(), what);
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    // The next write kind is not known.
    let mut s = S::new();
    let buffer = s.entity(6, 0, UNDEF, &[]);
    s.rec(0x3b, 19, &[&[obj(6, buffer)]]);
    let (v, _) = read(s.words());
    assert_eq!(v.unknown_records, 1, "{v:#?}");
}
