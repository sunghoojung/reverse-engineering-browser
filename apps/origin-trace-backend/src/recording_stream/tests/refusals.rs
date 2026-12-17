//! Words that no writer stores and that a lenient reader would take for
//! something else. Each case is the stream of a real execution with one word
//! changed, so a reader that accepts the change would be answering with a
//! guess; each also has the unchanged stream beside it, which decodes.
use super::{
    asm::Asm,
    decode::{decode, dump},
    files::{Disk, StreamSpec},
    js_ref::{JI::*, func, i},
    jspi::{Rig, expect, refused},
    reader::open,
    reference::{NO_CALLER, World},
    writer::Writer,
};
use crate::recording_stream::verify::Verdict;

fn verdict(words: Vec<u64>) -> Verdict {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    open(&disk, 1).verdict(None).unwrap()
}

#[test]
fn a_wasm_return_bit_is_always_0() {
    // A call to a host function, then a call to a Wasm function.
    let bodies = [
        Asm::new().call(0).call(2).drop_(),
        Asm::new().const_(1).drop_(),
    ];
    for (name, ones) in [("host call", 0usize), ("Wasm call", 1)] {
        let build = |bit: bool| {
            let mut r = Rig::new(1, &bodies);
            r.enter(1);
            // The call of the import, then the call of function 2.
            if ones == 0 {
                r.w.bit(bit);
                r.prologue();
                r.returned();
            } else {
                r.returned();
                r.prologue();
                r.w.bit(bit);
            }
            let steps = vec![
                r.at(1, 0),
                r.at(1, 1),
                r.at(2, 0),
                r.at(2, 1),
                r.at(2, 2),
                r.at(1, 2),
                r.at(1, 3),
            ];
            (r.words(), steps)
        };
        let (good, steps) = build(false);
        expect(name, good, &steps[..]);
        let (bad, _) = build(true);
        refused(
            &format!("{name} with a return bit of 1"),
            "return bit is 1",
            bad,
        );
    }
}

#[test]
fn a_javascript_return_bit_is_always_0() {
    for (name, last) in [("Return", Return), ("SuspendGenerator", Suspend)] {
        let mut w = World::new();
        let fns = w.define_js(vec![func(vec![i(Smi(1)), i(last)])]);
        let _ = w.js_call(fns[0], 2, NO_CALLER, 0);
        let (words, _) = w.finish();
        let good = decode(words.clone());
        assert!(good.is_end(), "{name}: {:?}\n{}", good.status, dump(&words));
        assert_eq!(good.frames_left, 0, "{name}: the frame leaves with its bit");
        // The word before the two of the `stream_end` holds the return's bit
        // as its last decision.
        let mut bad = words;
        let at = bad.len() - 3;
        assert_eq!(bad[at] >> 63, 0, "{name}: decisions stand before the end");
        assert_eq!(bad[at] & 1, 0, "{name}: the bit is 0");
        bad[at] |= 1;
        refused(&format!("{name} with a bit of 1"), "", bad);
    }
}

/// The width a `br_table` of `n` targets besides its default writes: the
/// smallest that holds 0 through `n`, at least 1.
fn width(n: u32) -> u32 {
    (u32::BITS - n.leading_zeros()).max(1)
}

#[test]
fn a_br_table_symbol_is_exactly_as_wide_as_the_contract_says() {
    for n in [1u32, 2, 3, 4, 7, 8, 15, 16] {
        // `n + 1` blocks, so that every target and the default is a label.
        let mut body = Asm::new();
        for _ in 0..=n {
            body = body.block();
        }
        let targets: Vec<u32> = (0..n).collect();
        body = body.const_(0).br_table(&targets, n);
        for _ in 0..=n {
            body = body.end();
        }
        let bodies = [body];
        let n = n as usize;
        // Operation indexes: the blocks 0..=n, the const, the br_table, the
        // ends, then the closing `end`. A target of depth d lands d + 1 ends
        // past the first one.
        let table = n + 2;
        let closing = 2 * n + 4;
        for index in [0usize, n / 2, n] {
            let build = |bits: u32| {
                let mut r = Rig::new(0, &bodies);
                r.enter(0);
                r.w.symbol(bits, index as u32);
                let mut steps: Vec<_> = (0..=table).map(|o| r.at(0, o)).collect();
                steps.extend((n + 4 + index..=closing).map(|o| r.at(0, o)));
                (r.words(), steps)
            };
            let (good, steps) = build(width(n as u32));
            expect(&format!("n {n} index {index}"), good, &steps);
            // A bit too wide leaves a decision nobody made (or, when the
            // function goes on, one a later instruction would read).
            let (wide, _) = build(width(n as u32) + 1);
            refused(&format!("n {n} index {index} one bit wide"), "", wide);
        }
    }
}

#[test]
fn common_records_name_no_payload_they_do_not_define() {
    type Break = Box<dyn Fn(&mut Writer)>;
    let cases: Vec<(&str, Break)> = vec![
        (
            "a time record with a payload",
            Box::new(|w| w.record(0x02, 5, &[1])),
        ),
        (
            "a checkpoint with a payload",
            Box::new(|w| {
                let at = w.next_index();
                w.record(0x07, 1, &[at, 5])
            }),
        ),
        (
            "a stream_end after a stream_end",
            Box::new(|w| {
                w.end(2);
                w.end(2)
            }),
        ),
        (
            "a record after the stream_end",
            Box::new(|w| {
                w.end(2);
                w.record(0x02, 0, &[1])
            }),
        ),
        (
            "decisions after the stream_end",
            Box::new(|w| {
                w.end(2);
                w.bit(true)
            }),
        ),
    ];
    for (name, make) in cases {
        let mut w = Writer::new();
        make(&mut w);
        let words = w.finish();
        let got = decode(words.clone());
        assert!(
            got.failed().is_some(),
            "{name}: the decode ended with {:?}\n{}",
            got.status,
            dump(&words)
        );
    }
    // The same records written as the contract says decode.
    let mut w = Writer::new();
    w.record(0x02, 0, &[1]);
    w.checkpoint();
    w.record(0x09, 1, &[1]);
    w.record(0x0a, 1, &[]);
    w.end(2);
    let words = w.finish();
    let got = decode(words.clone());
    assert!(got.is_end(), "{:?}\n{}", got.status, dump(&words));
}

#[test]
fn a_task_kind_after_the_tenth_is_a_reader_older_than_the_recording() {
    for (kind, whole) in [(1u64, true), (10, true), (0, false), (11, false)] {
        let mut w = Writer::new();
        w.record(0x09, kind, &[1]);
        w.record(0x0a, kind, &[]);
        w.end(2);
        let v = verdict(w.finish());
        // The coverage bits of the test stream cover nothing; the point is
        // condition 5.
        let five = v.conditions.iter().find(|c| c.number == 5).unwrap();
        assert_eq!(five.state == "pass", whole, "task kind {kind}: {v:#?}");
    }
}

#[test]
fn every_js_uncovered_reason_ends_the_claim_and_the_first_is_the_one_named() {
    // Reasons 1 to 5 are the contract's; a reason a later edition adds still
    // says that the stream does not describe all the JavaScript that ran.
    for reason in [1u64, 2, 3, 4, 5, 6] {
        let mut w = World::new();
        let fns = w.define_js(vec![func(vec![i(Smi(1)), i(Return)])]);
        let _ = w.js_call(fns[0], 2, NO_CALLER, 0);
        w.w.record(0x16, reason, &[]);
        let first = w.w.next_index() - 1;
        // A second record, of another reason, changes nothing: the first one
        // is where the claim ended.
        w.w.record(0x16, 7 - reason, &[]);
        let (words, _) = w.finish();
        let v = verdict(words);
        assert!(!v.whole, "reason {reason}: {v:#?}");
        let failure = v.first_failure.as_ref().unwrap();
        assert_eq!(failure.condition, 3, "reason {reason}: {v:#?}");
        assert_eq!(failure.word, Some(first), "reason {reason}: {v:#?}");
        assert!(
            failure.message.contains(&format!("reason {reason})")),
            "reason {reason}: {failure:?}"
        );
        let coverage = v.coverage.as_ref().unwrap();
        assert!(!coverage.javascript, "reason {reason}");
        assert!(coverage.wasm, "reason {reason}");
        // The control flow itself is still read to its end: conditions 4 and
        // 5 pass, so the decisions and entries before the record decoded.
        for number in [4, 5] {
            let c = v.conditions.iter().find(|c| c.number == number).unwrap();
            assert_eq!(c.state, "pass", "reason {reason}: {v:#?}");
        }
    }
}

#[test]
fn js_uncovered_ends_the_claim_that_the_stream_holds_all_the_javascript() {
    // A stream whose `stream_begin` claims JavaScript and Wasm, and says at
    // its start that it does not describe all the JavaScript.
    let mut w = World::new();
    w.w.record(0x16, 4, &[]);
    let at = w.w.next_index() - 1;
    let fns = w.define_js(vec![func(vec![i(Smi(1)), i(Return)])]);
    let _ = w.js_call(fns[0], 2, NO_CALLER, 0);
    let (words, _) = w.finish();
    // Control: the same stream without the record.
    let mut control = World::new();
    let fns = control.define_js(vec![func(vec![i(Smi(1)), i(Return)])]);
    let _ = control.js_call(fns[0], 2, NO_CALLER, 0);
    let (clean, _) = control.finish();
    let v = verdict(words);
    let clean = verdict(clean);
    assert!(clean.whole, "{clean:#?}");
    assert!(clean.coverage.as_ref().unwrap().javascript);
    assert!(!v.whole, "{v:#?}");
    let failure = v.first_failure.as_ref().unwrap();
    assert_eq!((failure.condition, failure.word), (3, Some(at)), "{v:#?}");
    assert!(failure.message.contains("js_uncovered"), "{failure:?}");
    assert!(!v.coverage.as_ref().unwrap().javascript);
    assert!(v.coverage.as_ref().unwrap().wasm);
}
