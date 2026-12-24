//! Light streams, versions 2 and 3 of the format: the outside inputs and none
//! of the steps. What one holds is read and judged as `inputs_complete`, never
//! as whole, and a stream that breaks the rules of one is refused. What only
//! version 3 has is in `light_wasm.rs`.
use super::{
    files::{Disk, StreamSpec},
    inputs::{S, UNDEF, error_of_case, int, not_kept, read, short, stream_with_marks},
    reader::looped,
    recording_verdict::{reasons, summary},
    writer::entry,
};
use crate::recording_stream::{
    error::Reason,
    reader::{StreamReader, index_path},
};

const PLACE: u8 = 0x3e;

/// `script_id | kind << 32`, function and offset, start.
fn js_place(script: u64, function: u64, offset: u64, start: u64) -> [u64; 3] {
    [script | 1 << 32, function | offset << 32, start]
}

/// The first words of a light stream: a script and one callback, entity 1.
pub(super) fn light() -> S {
    let mut s = S::new();
    s.w.words[0] = s.w.words[0] & !0xffff_ffff_ffff | 2;
    s.w.words[4] = 4;
    s.w.script(7, "f(); g();", None, 0);
    s.entity(12, 0, short(b"cb"), &[int(2)]);
    s
}

pub(super) fn crossing(s: &mut S) {
    s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
    s.ret(0, 1, &[&[UNDEF]]);
}

pub(crate) fn light_words(marks: &[u8]) -> Vec<u64> {
    let mut s = light();
    s.rec(PLACE, 1, &[&js_place(7, 0, 4, 0)]);
    crossing(&mut s);
    s.rec(PLACE, 2, &[&js_place(7, 0, 9, 0)]);
    crossing(&mut s);
    // Back at the first place: named by its number alone.
    s.rec(PLACE, 1, &[]);
    crossing(&mut s);
    crossing(&mut s);
    s.rec(PLACE, 3, &[&[3 | 2 << 32, 12 | 0x40 << 32, 0]]);
    crossing(&mut s);
    // No code of the page is on the stack.
    s.rec(PLACE, 0, &[]);
    crossing(&mut s);
    for m in marks {
        s.call(2, 1, &[&[UNDEF, UNDEF, 1, not_kept(*m, 1)]]);
        s.ret(0, 1, &[&[UNDEF]]);
    }
    // A stack overflow says how many functions were on the stack.
    s.rec(0x39, 4, &[&[0, 0, 11_000]]);
    s.words()
}

/// The same records in a stream of version 1 with nothing else changed.
fn as_full(mut words: Vec<u64>) -> Vec<u64> {
    words[0] = words[0] & !0xffff_ffff_ffff | 1;
    words[4] = 7;
    words
}

#[test]
fn a_light_stream_with_every_input_is_inputs_complete_and_not_whole() {
    let (v, report) = read(light_words(&[]));
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.verdict, "inputs_complete", "{v:#?}");
    assert!(!v.whole);
    assert_eq!(v.records, Some("inputs_only"));
    assert!(v.inputs.held && v.first_failure.is_none());
    assert!(v.conditions.iter().all(|c| c.state == "pass"), "{v:#?}");
    assert!(v.conditions[2].name.contains("light stream"));
    assert_eq!(v.outside_inputs.crossings, 6);
    let c = v.coverage.unwrap();
    assert!(!c.javascript && !c.wasm && c.outside_inputs);
    // A full stream keeps its own words.
    let (v, _) = read(looped(3, 1).0);
    assert_eq!(v.records, Some("steps_and_inputs"));
    assert!(v.whole && !v.conditions[2].name.contains("light"));
}

#[test]
fn a_light_stream_with_a_mark_is_not_complete() {
    let (v, _) = read(light_words(&[3]));
    assert_eq!(v.verdict, "not_whole", "{v:#?}");
    let failure = v.first_failure.unwrap();
    assert!(failure.message.contains("marked as not held"));
    assert!(failure.word.is_some());
}

#[test]
fn a_light_stream_claims_the_outside_inputs_and_nothing_else() {
    for bits in [0u64, 1, 2, 3, 5, 6, 7, 12] {
        let mut words = light_words(&[]);
        words[4] = bits;
        let (v, _) = read(words);
        assert_eq!(v.verdict, "not_whole", "coverage {bits}: {v:#?}");
        assert_eq!(v.first_failure.unwrap().condition, 3);
    }
    // The coverage of a light stream in version 1 is a full stream that
    // lacks both languages.
    let (v, _) = read(stream_with_marks(4, &[]));
    assert_eq!(v.verdict, "not_whole");
}

#[test]
fn a_step_in_a_light_stream_is_refused() {
    let begin = light().w.next_index();
    let with = |add: &dyn Fn(&mut S)| {
        let mut s = light();
        add(&mut s);
        crossing(&mut s);
        s.words()
    };
    let cases: [(&str, Vec<u64>); 5] = [
        ("a decision", with(&|s| s.w.bit(true))),
        ("an entry", with(&|s| s.w.words.push(entry(0, 1, 0)))),
        (
            "a task",
            with(&|s| {
                s.rec(0x09, 1, &[&[5]]);
            }),
        ),
        (
            "a JavaScript function",
            with(&|s| {
                s.rec(0x10, 1, &[&[0]]);
            }),
        ),
        (
            "a Wasm module",
            with(&|s| {
                s.rec(0x20, 1, &[&[0]]);
            }),
        ),
    ];
    for (what, words) in cases {
        assert_eq!(
            error_of_case(words, what),
            (Reason::BadWord, begin),
            "{what}"
        );
    }
}

#[test]
fn an_unknown_version_is_refused() {
    let mut words = light_words(&[]);
    words[0] += 1;
    let (v, _) = read(words.clone());
    assert_eq!(v.verdict, "inputs_complete", "version 3: {v:#?}");
    words[0] += 1;
    assert_eq!(error_of_case(words, "version 4"), (Reason::BadStart, 0));
}

#[test]
fn places_are_numbered_in_order_and_described_once() {
    let refused = |what: &str, reason: Reason, parts: &[(u64, &[u64])]| {
        let mut s = light();
        for (n, words) in parts {
            s.rec(PLACE, *n, &[words]);
        }
        crossing(&mut s);
        assert_eq!(error_of_case(s.words(), what).0, reason, "{what}");
    };
    let one = js_place(7, 0, 4, 0);
    let two = js_place(7, 0, 9, 0);
    refused("a number left out", Reason::BadWord, &[(2, &one)]);
    refused("no description", Reason::BadWord, &[(1, &[])]);
    refused("half of one", Reason::BadWord, &[(1, &one[..2])]);
    refused(
        "described twice",
        Reason::BadWord,
        &[(1, &one), (2, &two), (1, &one)],
    );
    refused("no change", Reason::BadWord, &[(1, &one), (1, &[])]);
    refused("no change from none", Reason::BadWord, &[(0, &[])]);
    refused(
        "a script the stream lacks",
        Reason::Undefined,
        &[(1, &js_place(8, 0, 4, 0))],
    );
    refused(
        "a third language",
        Reason::BadWord,
        &[(1, &[7 | 3 << 32, 0, 0])],
    );
    refused(
        "a start in Wasm",
        Reason::BadWord,
        &[(1, &[7 | 2 << 32, 0, 5])],
    );
}

#[test]
fn a_place_and_a_depth_belong_to_light_streams_only() {
    // A place in version 1 is a kind this reader does not know there.
    let mut s = light();
    s.rec(PLACE, 1, &[&js_place(7, 0, 4, 0)]);
    let (v, _) = read(as_full(s.words()));
    assert_eq!(v.verdict, "not_whole");
    assert_eq!(v.unknown_records, 1);
    // Before V8 patch 0054 an overflow had two words in version 1 and three in
    // version 2.
    let overflow = |words: &[u64]| {
        let mut s = light();
        s.rec(0x39, 4, &[words]);
        s.words()
    };
    assert!(read(overflow(&[0, 0, 9])).1.error.is_none());
    error_of_case(overflow(&[0, 0]), "a light overflow with no depth");
    assert!(read(as_full(overflow(&[0, 0]))).1.error.is_none());
    error_of_case(as_full(overflow(&[0, 0, 9])), "a full overflow with one");
}

#[test]
fn a_full_stack_says_where_it_is_in_both_streams() {
    let stack = |functions: u64, place: [u64; 3], known: &[u64]| {
        let mut s = light();
        let room = (-64i64) as u64;
        let words = [
            &[900_000, 984_000, functions, 2, 0xd1],
            &place[..],
            &[room, 128, 0xd2],
            known,
        ];
        s.rec(0x39, 4, &words);
        s.words()
    };
    let refused = |name: &str, reason: Reason, words: Vec<u64>| {
        assert_eq!(error_of_case(words, name).0, reason, "{name}");
    };
    for known in [&[0x7f][..], &[u64::MAX, 3]] {
        let words = stack(4, js_place(7, 1, 30, 64), known);
        assert!(read(words.clone()).1.error.is_none());
        assert!(read(as_full(words)).1.error.is_none());
    }
    assert!(read(stack(4, [9 | 2 << 32, 12, 0], &[0])).1.error.is_none());
    refused(
        "a function of a script the stream lacks",
        Reason::Undefined,
        stack(4, js_place(8, 1, 30, 64), &[0x7f]),
    );
    refused(
        "functions without a place",
        Reason::BadWord,
        stack(4, [0; 3], &[0]),
    );
    refused(
        "a full stack without its variables",
        Reason::BadWord,
        stack(4, js_place(7, 1, 30, 64), &[]),
    );
}

/// The place in force and the number defined come back from a checkpoint.
#[test]
fn a_checkpoint_keeps_the_place() {
    let mut s = light();
    let mut wrong = 0;
    for n in 1..=40u64 {
        s.rec(PLACE, n, &[&js_place(7, 0, n, 0)]);
        crossing(&mut s);
        if n == 40 {
            wrong = s.rec(PLACE, n, &[]);
        }
    }
    let words = s.words();
    let disk = Disk::new();
    // First all but the wrong record, then the rest in a new reader, which
    // goes on from the checkpoint the first one left.
    disk.write(
        &[StreamSpec::new(
            1,
            words[..wrong as usize].to_vec(),
            "writing",
        )],
        false,
    );
    let reader = super::reader::open(&disk, 1);
    reader.set_checkpoint_interval(16);
    assert!(reader.build(None).unwrap().error.is_none());
    drop(reader);
    assert!(index_path(disk.session(), 1).exists());
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let report = super::reader::open(&disk, 1).build(None).unwrap();
    let error = report.error.expect("place 40 twice");
    assert_eq!(error.pos.unwrap().word, wrong);
    assert!(error.message.contains("place 40"), "{}", error.message);
}

fn stream(n: u64, words: Vec<u64>) -> StreamSpec {
    StreamSpec::new(n, words, "ended")
}

#[test]
fn a_light_recording_is_inputs_complete_and_never_complete() {
    let disk = Disk::new();
    disk.write(
        &[stream(1, light_words(&[])), stream(2, light_words(&[]))],
        true,
    );
    let s = summary(&disk);
    assert_eq!(s.verdict, "inputs_complete", "{s:#?}");
    assert!(!s.complete && s.inputs.held);
    assert_eq!((s.streams, s.whole_streams), (2, 0));
    assert_eq!(s.inputs_complete_streams, 2);
    assert!(reasons(&s).contains("only a replay"), "{}", reasons(&s));

    // One full stream beside it does not make the recording complete.
    let disk = Disk::new();
    disk.write(
        &[stream(1, light_words(&[])), stream(2, looped(3, 1).0)],
        true,
    );
    assert!(!summary(&disk).complete);

    // One lost input is enough to lose the claim.
    let disk = Disk::new();
    disk.write(
        &[stream(1, light_words(&[])), stream(2, light_words(&[3]))],
        true,
    );
    let s = summary(&disk);
    assert_eq!(s.verdict, "not_complete", "{s:#?}");
    assert!(!s.inputs.held);

    // While the recorder writes, nothing is settled.
    let disk = Disk::new();
    disk.write(&[stream(1, light_words(&[]))], false);
    assert_eq!(summary(&disk).verdict, "pending");
}

#[test]
fn steps_of_a_light_stream_are_refused_with_the_way_to_get_them() {
    let open = |words: Vec<u64>| -> (Disk, std::sync::Arc<StreamReader>) {
        let disk = Disk::new();
        disk.write(&[stream(1, words)], true);
        let reader = super::reader::open(&disk, 1);
        (disk, reader.into())
    };
    let (_disk, reader) = open(light_words(&[]));
    // Before any index is built.
    let error = reader.expect_steps().unwrap_err();
    assert_eq!(error.reason, Reason::StepsNotRecorded);
    assert!(error.message.contains("replay"), "{}", error.message);
    // The inputs can still be read: the walk itself is not refused.
    assert!(reader.build(None).unwrap().error.is_none());
    let (_disk, reader) = open(looped(3, 1).0);
    reader.expect_steps().unwrap();
}
