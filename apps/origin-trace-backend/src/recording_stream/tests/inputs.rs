//! Outside input records: streams written by an encoder made from the
//! contract's tables alone, and read back through the files, the walker, the
//! index and the verdict.
use super::{
    cases::{agrees, host},
    files::{Disk, StreamSpec},
    js_ref::{JI::*, func, i},
    reader::{open, whole},
    reference::{NO_CALLER, World},
    writer::Writer,
};
use crate::recording_stream::{build::BuildReport, error::Reason, verify::Verdict};
use std::time::Duration;

const M56: u64 = (1 << 56) - 1;

pub(super) fn cell(tag: u8, data: u64) -> u64 {
    (tag as u64) << 56 | data
}
pub(super) fn int(v: i64) -> u64 {
    cell(4, v as u64 & M56)
}
pub(super) fn short(s: &[u8]) -> u64 {
    assert!(s.len() <= 7);
    let data = s
        .iter()
        .enumerate()
        .fold(0u64, |d, (n, b)| d | (*b as u64) << (8 * n));
    cell(0x10 + s.len() as u8, data)
}
pub(super) fn obj(kind: u8, n: u64) -> u64 {
    cell(0x0c, (kind as u64) << 48 | n)
}
pub(super) fn not_kept(reason: u8, measure: u64) -> u64 {
    cell(0x0d, (reason as u64) << 48 | measure)
}
pub(super) fn attrs(bits: u64) -> u64 {
    cell(7, bits)
}
pub(super) fn double(v: f64) -> [u64; 2] {
    [cell(5, 0), v.to_bits()]
}
pub(super) const UNDEF: u64 = 0;
pub(super) const NULL: u64 = 1 << 56;
pub(super) const FALSE: u64 = 2 << 56;
pub(super) const TRUE: u64 = 3 << 56;
pub(super) const HOLE: u64 = 6 << 56;

pub(super) fn descriptor(kind: u8, flags: u8, size: u64) -> u64 {
    (kind as u64) << 56 | (flags as u64) << 48 | size
}

/// A stream with the coverage of all three inputs, and what an encoder needs
/// to number what it defines.
pub(super) struct S {
    pub(super) w: Writer,
    pub(super) entities: u64,
}

impl S {
    pub(super) fn new() -> Self {
        let mut w = Writer::new();
        // stream_begin: header, t, version, flag hash, coverage.
        w.words[4] = 7;
        Self { w, entities: 0 }
    }

    pub(super) fn rec(&mut self, kind: u8, payload: u64, parts: &[&[u64]]) -> u64 {
        let words: Vec<u64> = parts.iter().flat_map(|p| p.iter().copied()).collect();
        let at = self.w.next_index();
        self.w.record(kind, payload, &words);
        at
    }

    pub(super) fn string1(&mut self, bytes: &[u8]) -> u64 {
        cell(8, self.w.blob(5, bytes))
    }
    pub(super) fn string2(&mut self, units: &[u16]) -> u64 {
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        cell(9, self.w.blob(5, &bytes))
    }
    pub(super) fn big(&mut self, negative: bool, magnitude: &[u8]) -> u64 {
        let mut bytes = vec![negative as u8];
        bytes.extend_from_slice(magnitude);
        cell(0x0a, self.w.blob(5, &bytes))
    }

    pub(super) fn entity(&mut self, kind: u8, flags: u8, name: u64, extra: &[u64]) -> u64 {
        self.entities += 1;
        self.rec(
            0x30,
            self.entities,
            &[&[descriptor(kind, flags, 0), name], extra],
        );
        self.entities
    }

    pub(super) fn call(&mut self, call_kind: u64, callback: u64, parts: &[&[u64]]) -> u64 {
        self.rec(0x32, call_kind << 42 | callback, parts)
    }
    pub(super) fn ret(&mut self, flags: u64, callback: u64, parts: &[&[u64]]) -> u64 {
        self.rec(0x33, flags << 42 | callback, parts)
    }

    pub(super) fn words(mut self) -> Vec<u64> {
        self.w.end(2);
        self.w.finish()
    }
}

/// A stream with the coverage `bits`, one call across the boundary, and one
/// `not kept` cell for each reason in `marks`.
pub(super) fn stream_with_marks(bits: u64, marks: &[u8]) -> Vec<u64> {
    let mut s = S::new();
    s.w.words[4] = bits;
    s.entity(12, 0, short(b"cb"), &[int(2)]);
    let cells: Vec<u64> = [UNDEF, UNDEF, marks.len() as u64]
        .into_iter()
        .chain(marks.iter().map(|r| not_kept(*r, 1)))
        .collect();
    s.call(2, 1, &[&cells]);
    s.ret(0, 1, &[&[UNDEF]]);
    s.words()
}

pub(super) fn read(words: Vec<u64>) -> (Verdict, BuildReport) {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    let report = reader.build(None).unwrap();
    (reader.verdict(None).unwrap(), report)
}

pub(super) fn whole_verdict(words: Vec<u64>) -> Verdict {
    let (v, report) = read(words);
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert!(v.coverage.as_ref().unwrap().outside_inputs);
    v
}

/// The reason and word of the decoder's error.
pub(super) fn error_of(words: Vec<u64>) -> (Reason, u64) {
    error_of_case(words, "")
}

pub(super) fn error_of_case(words: Vec<u64>, what: &str) -> (Reason, u64) {
    let (_, report) = read(words);
    let Some(error) = report.error else {
        panic!("{what}: the stream decoded to word {}", report.words_read);
    };
    (error.reason, error.pos.unwrap().word)
}

/// The contract's example: a page reads `document.cookie`.
#[test]
fn the_worked_example_of_the_contract_decodes() {
    let mut s = S::new();
    let name = s.string1(b"get cookie");
    let document = s.string1(b"Document");
    let call_kind = int(3);
    s.entity(12, 0, name, &[call_kind]);
    s.entity(1, 0x0a, document, &[]);
    s.call(3, 1, &[&[obj(1, 2), short(b"cookie"), 0]]);
    // The words of "a=1": 0x13 in bits 63..56 and 61 3d 31 in the low bytes.
    let a = short(b"a=1");
    assert_eq!(a, 0x13_00_00_00_00_31_3d_61);
    s.ret(0, 1, &[&[a]]);
    let v = whole_verdict(s.words());
    let inputs = v.outside_inputs;
    assert_eq!(
        (
            inputs.records,
            inputs.entities,
            inputs.crossings,
            inputs.open_crossings
        ),
        (4, 2, 1, 0)
    );
    assert_eq!(inputs.values_lost, 0);
}

/// Every record kind and sub-kind the contract defines, in a layout it allows.
#[test]
fn every_record_and_sub_kind_in_its_layout_is_whole() {
    let mut s = S::new();
    let text = s.string1(b"a name longer than seven");
    let wide = s.string2(&[0x41, 0x2603, 0xd800]);
    let big = s.big(true, &[1, 2, 3]);
    let nothing = s.string1(b"");
    // One entity of every kind.
    let buffer = s.entity(6, 0x10, short(b"buf"), &[]);
    let _ = nothing;
    let host_object = s.entity(1, 0x02, text, &[]);
    let function = s.entity(2, 0, short(b"f"), &[0x0000_0007_0000_0003]);
    let ordinary = s.entity(3, 0, UNDEF, &[]);
    let array = s.entity(4, 0x20, UNDEF, &[]);
    s.entity(5, 0, short(b"Error"), &[]);
    s.entity(7, 0, UNDEF, &[obj(6, buffer), int(16), int(2)]);
    let promise = s.entity(8, 0, UNDEF, &[]);
    s.entity(9, 0, UNDEF, &[]);
    s.entity(10, 0x08, short(b"Map"), &[]);
    let symbol = s.entity(11, 0, short(b"tag"), &[]);
    let callback = s.entity(12, 0, short(b"cb"), &[int(2)]);
    // Slots: array elements with a hole, an element that is a double; an
    // ordinary object's properties with attributes, a symbol key, an accessor.
    s.rec(
        0x31,
        array,
        &[
            &[0],
            &[int(1), HOLE, short(b"x"), TRUE, NULL, FALSE, UNDEF],
            &double(1.5),
            &double(f64::NAN),
            &[big, wide, obj(3, ordinary)],
        ],
    );
    s.rec(
        0x31,
        ordinary,
        &[
            &[0],
            &[short(b"k"), int(-7)],
            &[attrs(0b101), short(b"hidden"), TRUE],
            &[int(3), text],
            &[obj(11, symbol), obj(3, ordinary)],
            &[short(b"get"), not_kept(4, 0)],
            &[short(b"p"), not_kept(5, 0)],
            &[short(b"q"), not_kept(6, 0x10b)],
            &[short(b"r"), not_kept(7, 0)],
        ],
    );
    // Buffers: by blob, inline, and one that says why not.
    let bytes = s.w.blob(5, &[7u8; 100]);
    s.rec(0x36, buffer, &[&[0, 100, bytes]]);
    s.rec(
        0x36,
        1 << 42 | buffer,
        &[&[128, 11, u64::from_le_bytes([1; 8]), 0x0001_0101]],
    );
    s.rec(0x36, 2 << 42 | buffer, &[&[0, 5, 9]]);
    // A call of every call kind, with a result or without.
    for kind in 1..=17u64 {
        let key = match kind {
            1 => obj(2, function),
            5..=10 => int(4),
            _ => short(b"key"),
        };
        s.call(
            kind,
            callback,
            &[&[obj(1, host_object), key, 2, int(1), TRUE]],
        );
        if kind == 11 {
            s.ret(4, callback, &[]);
        } else if kind == 12 {
            s.ret(1, callback, &[&[obj(5, 6)]]);
        } else {
            s.ret(0, callback, &[&[short(b"ok")]]);
        }
    }
    // Entries: a call, a construct, a script, a microtask run; and exits.
    for (entry, flags) in [(1u64, 0u64), (2, 0), (3, 0), (4, 1)] {
        s.rec(
            0x34,
            flags << 8 | entry,
            &[&[obj(2, function), UNDEF, 1, int(5)]],
        );
        s.rec(0x35, 0, &[&[short(b"r")]]);
    }
    s.rec(0x34, 1, &[&[obj(2, function), UNDEF, 0]]);
    s.rec(0x35, 1, &[&[obj(5, 6)]]);
    s.rec(0x34, 1, &[&[obj(2, function), UNDEF, 0]]);
    s.rec(0x35, 2, &[]);
    s.rec(0x37, 0, &[&[obj(8, promise), int(1)]]);
    s.rec(0x37, 1, &[&[obj(8, promise), obj(5, 6)]]);
    // Callbacks of V8.
    s.rec(0x38, 1, &[&[text, int(1), UNDEF]]);
    s.rec(0x38, 1, &[&[text, int(0), short(b"safe")]]);
    s.rec(0x38, 2, &[&[text, TRUE]]);
    s.rec(
        0x38,
        3,
        &[&[
            text,
            short(b"./m.js"),
            int(0),
            1,
            short(b"type"),
            short(b"json"),
            UNDEF,
        ]],
    );
    s.rec(
        0x38,
        3,
        &[&[UNDEF, short(b"x"), int(1), 0, obj(8, promise)]],
    );
    s.rec(0x38, 4, &[&[obj(3, ordinary)]]);
    s.rec(0x38, 5, &[&[TRUE]]);
    s.rec(0x38, 6, &[&[FALSE, UNDEF]]);
    s.rec(0x38, 7, &[&[TRUE, obj(3, ordinary)]]);
    s.rec(0x38, 8, &[&[obj(1, host_object), int(2), UNDEF]]);
    s.rec(0x38, 9, &[&[obj(5, 6), text]]);
    s.rec(0x38, 10, &[&[int(1)]]);
    s.rec(0x38, 11, &[&[short(b"mod"), UNDEF]]);
    s.rec(0x38, 12, &[&[obj(3, ordinary)]]);
    s.rec(0x38, 13, &[&[obj(1, host_object), TRUE]]);
    // Reads of the machine.
    s.rec(0x39, 1, &[&[1_700_000_000_000f64.to_bits()]]);
    s.rec(0x39, 1 | 1 << 8, &[]);
    s.rec(0x39, 2, &[&[0x0123_4567_89ab_cdef]]);
    for outcome in 0..=2u64 {
        s.rec(0x39, 3 | outcome << 8, &[]);
    }
    s.rec(0x39, 4, &[&[900_000, 984_000]]);
    for limit in 1..=5u64 {
        s.rec(0x39, 5, &[&[limit, 1 << 33]]);
    }
    // From V8 patch 0054 on these say which request was refused.
    s.rec(0x39, 5, &[&[1, 1 << 32, 4]]);
    s.rec(0x39, 5, &[&[5, 65536, 125]]);
    s.rec(
        0x39,
        6,
        &[&[short(b"en-US"), short(b"UTC"), text, UNDEF, int(1)]],
    );
    s.rec(0x39, 6 | 1 << 8, &[&[UNDEF, UNDEF, UNDEF, UNDEF, int(0)]]);
    s.rec(0x39, 7, &[&[obj(6, buffer), int(3)]]);
    s.rec(0x39, 8, &[&[(-1_700_000_000_000_000_000i64) as u64]]);
    s.rec(0x39, 9, &[&[obj(8, promise)]]);
    s.rec(0x39, 9 | 2 << 8, &[&[obj(8, promise)]]);
    for label in 1..=5u64 {
        s.rec(0x3a, label, &[&[short(b"task")]]);
    }
    // Writes of the embedder, every kind.
    let (o, k, v) = (obj(3, ordinary), short(b"k"), int(1));
    s.rec(0x3b, 1, &[&[o, k, v]]);
    s.rec(0x3b, 2, &[&[o, int(0), v]]);
    s.rec(0x3b, 3, &[&[o, k, v, UNDEF, UNDEF, int(0b1_0001_1001)]]);
    s.rec(0x3b, 4, &[&[o, k]]);
    s.rec(0x3b, 5, &[&[o, NULL]]);
    s.rec(0x3b, 6, &[&[o, int(2)]]);
    s.rec(0x3b, 7, &[&[o, obj(11, symbol), v]]);
    s.rec(0x3b, 8, &[&[o, k, v]]);
    s.rec(0x3b, 9, &[&[o, k]]);
    s.rec(0x3b, 10, &[&[o]]);
    s.rec(0x3b, 11, &[&[o, v]]);
    s.rec(0x3b, 12, &[&[o, v]]);
    s.rec(0x3b, 13, &[&[o]]);
    // Reads of the embedder that bring an object back.
    s.entity(3, 0x08, UNDEF, &[]);
    s.rec(0x3c, 1, &[&[o, k, obj(3, s.entities)]]);
    s.entity(3, 0x08, UNDEF, &[]);
    s.rec(0x3c, 2, &[&[o, int(2), obj(3, s.entities)]]);
    s.entity(3, 0x08, UNDEF, &[]);
    s.rec(0x3c, 3, &[&[o, obj(11, symbol), obj(3, s.entities)]]);
    s.entity(3, 0x08, UNDEF, &[]);
    s.rec(0x3c, 4, &[&[o, UNDEF, obj(3, s.entities)]]);
    let v = whole_verdict(s.words());
    assert_eq!(v.outside_inputs.entities, 16);
    assert_eq!(v.outside_inputs.values_lost, 0, "{v:#?}");
    assert_eq!(v.unknown_records, 0);
}

/// Inside a group a cell may name an entity the group defines later; a cell
/// that names one nothing ever defines is damage.
#[test]
fn a_cycle_names_an_entity_defined_later_in_its_group() {
    let mut s = S::new();
    let a = s.entity(3, 0, UNDEF, &[]);
    s.rec(
        0x31,
        a,
        &[&[0, short(b"self"), obj(3, a), short(b"next"), obj(3, a + 1)]],
    );
    let b = s.entity(3, 0, UNDEF, &[]);
    s.rec(0x31, b, &[&[0, short(b"back"), obj(3, a)]]);
    let cb = s.entity(12, 0, UNDEF, &[int(2)]);
    s.call(2, cb, &[&[UNDEF, UNDEF, 1, obj(3, b)]]);
    s.ret(0, cb, &[&[UNDEF]]);
    whole_verdict(s.words());

    let mut s = S::new();
    let a = s.entity(3, 0, UNDEF, &[]);
    s.rec(0x31, a, &[&[0, short(b"gone"), obj(3, 5)]]);
    let at = s.w.next_index();
    s.rec(0x39, 2, &[&[1]]);
    assert_eq!(error_of(s.words()), (Reason::Undefined, at));
}

/// Each way a record can break its layout, and where the decoder says.
#[test]
fn damaged_records_are_refused_at_the_word() {
    // (what, how it is damaged, the reason) over a stream that has entity 1
    // (a callback), entity 2 (an object) and an input blob 3.
    type Case = (&'static str, Box<dyn Fn(&mut S) -> u64>, Reason);
    let cases: Vec<Case> = vec![
        (
            "an entity out of order",
            Box::new(|s| s.rec(0x30, 9, &[&[descriptor(3, 0, 0), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "an entity of kind 0",
            Box::new(|s| s.rec(0x30, 3, &[&[descriptor(0, 0, 0), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "an entity with a reserved flag",
            Box::new(|s| s.rec(0x30, 3, &[&[descriptor(3, 0x80, 0), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "a function without its script word",
            Box::new(|s| s.rec(0x30, 3, &[&[descriptor(2, 0, 0), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "an object entity with an extra word",
            Box::new(|s| s.rec(0x30, 3, &[&[descriptor(3, 0, 0), UNDEF, 5]])),
            Reason::BadWord,
        ),
        (
            "a call that names an entity nothing defined",
            Box::new(|s| s.call(2, 9, &[&[UNDEF, UNDEF, 0]])),
            Reason::Undefined,
        ),
        (
            "a call with an unknown tag in a cell",
            Box::new(|s| s.call(2, 1, &[&[UNDEF, cell(0x1f, 0), 0]])),
            Reason::BadWord,
        ),
        (
            "a cell with data its tag does not use",
            Box::new(|s| s.call(2, 1, &[&[cell(0, 1), UNDEF, 0]])),
            Reason::BadWord,
        ),
        (
            "a short string with bytes past its length",
            Box::new(|s| s.call(2, 1, &[&[cell(0x11, 0x4141), UNDEF, 0]])),
            Reason::BadWord,
        ),
        (
            "an object cell of entity kind 0",
            Box::new(|s| s.call(2, 1, &[&[obj(0, 1), UNDEF, 0]])),
            Reason::BadWord,
        ),
        (
            "an object cell that names an entity nothing defined",
            Box::new(|s| s.call(2, 1, &[&[obj(3, 77), UNDEF, 0]])),
            Reason::Undefined,
        ),
        (
            "a string cell whose blob is not defined",
            Box::new(|s| s.call(2, 1, &[&[cell(8, 50), UNDEF, 0]])),
            Reason::Undefined,
        ),
        (
            "a string cell whose blob is a module's bytes",
            Box::new(|s| {
                let blob = s.w.blob(3, b"\0asm");
                s.call(2, 1, &[&[cell(8, blob), UNDEF, 0]])
            }),
            Reason::BadBlob,
        ),
        (
            "a string of two-byte units whose blob has an odd length",
            Box::new(|s| {
                let blob = s.w.blob(5, b"abc");
                s.call(2, 1, &[&[cell(9, blob), UNDEF, 0]])
            }),
            Reason::BadBlob,
        ),
        (
            "a hole where a value stands",
            Box::new(|s| s.call(2, 1, &[&[HOLE, UNDEF, 0]])),
            Reason::BadWord,
        ),
        (
            "a double that ends the record",
            Box::new(|s| s.call(2, 1, &[&[UNDEF, UNDEF, 1, cell(5, 0)]])),
            Reason::BadWord,
        ),
        (
            "more cells than the argument count",
            Box::new(|s| s.call(2, 1, &[&[UNDEF, UNDEF, 0, int(1)]])),
            Reason::BadWord,
        ),
        (
            "a return that closes nothing",
            Box::new(|s| s.ret(0, 1, &[&[UNDEF]])),
            Reason::Inconsistent,
        ),
        (
            "a return that names another callback",
            Box::new(|s| {
                s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
                s.ret(0, 2, &[&[UNDEF]])
            }),
            Reason::Inconsistent,
        ),
        (
            "a return with a reserved flag",
            Box::new(|s| {
                s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
                s.ret(0x10, 1, &[&[UNDEF]])
            }),
            Reason::BadWord,
        ),
        (
            "a return that holds a result its flags say it has not",
            Box::new(|s| {
                s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
                s.ret(4, 1, &[&[UNDEF]])
            }),
            Reason::BadWord,
        ),
        (
            "an exit that closes no entry",
            Box::new(|s| s.rec(0x35, 0, &[&[UNDEF]])),
            Reason::Inconsistent,
        ),
        (
            "an exit that closes a call",
            Box::new(|s| {
                s.call(2, 1, &[&[UNDEF, UNDEF, 0]]);
                s.rec(0x35, 0, &[&[UNDEF]])
            }),
            Reason::Inconsistent,
        ),
        (
            "an entry with a flag its kind does not have",
            Box::new(|s| s.rec(0x34, 1 << 8 | 1, &[&[UNDEF, UNDEF, 0]])),
            Reason::BadWord,
        ),
        (
            "a settle whose promise is not an object",
            Box::new(|s| s.rec(0x37, 0, &[&[int(1), int(1)]])),
            Reason::BadWord,
        ),
        (
            "a settle with a reserved payload bit",
            Box::new(|s| s.rec(0x37, 2, &[&[obj(8, 2), int(1)]])),
            Reason::BadWord,
        ),
        (
            "a buffer whose blob is shorter than its length",
            Box::new(|s| {
                let blob = s.w.blob(5, &[0; 10]);
                s.rec(0x36, 2, &[&[0, 11, blob]])
            }),
            Reason::BadWord,
        ),
        (
            "a buffer with flags 3",
            Box::new(|s| s.rec(0x36, 3 << 42 | 2, &[&[0, 1, 1]])),
            Reason::BadWord,
        ),
        (
            "an inline buffer with padding that is not 0",
            Box::new(|s| s.rec(0x36, 1 << 42 | 2, &[&[0, 3, 0x0100_0000_0000_0000 | 7]])),
            Reason::BadWord,
        ),
        (
            "a buffer that is not an entity",
            Box::new(|s| s.rec(0x36, 40, &[&[0, 0, 0]])),
            Reason::BadWord,
        ),
        (
            "a callback that has a word too many",
            Box::new(|s| s.rec(0x38, 5, &[&[TRUE, TRUE]])),
            Reason::BadWord,
        ),
        (
            "a callback that has a word too few",
            Box::new(|s| s.rec(0x38, 8, &[&[obj(2, 2), int(1)]])),
            Reason::BadWord,
        ),
        (
            "a read with a reserved payload bit",
            Box::new(|s| s.rec(0x39, 1 << 20 | 2, &[&[1]])),
            Reason::BadWord,
        ),
        (
            "an Atomics.wait outcome that is unknown",
            Box::new(|s| s.rec(0x39, 3 | 5 << 8, &[])),
            Reason::BadWord,
        ),
        (
            "a memory limit that is unknown",
            Box::new(|s| s.rec(0x39, 5, &[&[6, 100]])),
            Reason::BadWord,
        ),
        (
            "a request for memory without a number",
            Box::new(|s| s.rec(0x39, 5, &[&[1, 100, 0]])),
            Reason::BadWord,
        ),
        (
            "a numbered request for a limit of V8's own",
            Box::new(|s| s.rec(0x39, 5, &[&[4, 100, 1]])),
            Reason::BadWord,
        ),
        (
            "a label that is not a string",
            Box::new(|s| s.rec(0x3a, 1, &[&[int(5)]])),
            Reason::BadWord,
        ),
        (
            "a write whose target is not an object",
            Box::new(|s| s.rec(0x3b, 1, &[&[int(1), short(b"k"), int(1)]])),
            Reason::BadWord,
        ),
        (
            "a write with a key that is not a key",
            Box::new(|s| s.rec(0x3b, 1, &[&[obj(3, 2), TRUE, int(1)]])),
            Reason::BadWord,
        ),
        (
            "a get that names no holder",
            Box::new(|s| s.rec(0x3c, 1, &[&[UNDEF, short(b"k"), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "slots of an entity that does not exist",
            Box::new(|s| s.rec(0x31, 30, &[&[0]])),
            Reason::Undefined,
        ),
        (
            "attributes with no key after them",
            Box::new(|s| s.rec(0x31, 2, &[&[0, attrs(1)]])),
            Reason::BadWord,
        ),
        (
            "attributes with a bit that does not exist",
            Box::new(|s| s.rec(0x31, 2, &[&[0, attrs(8), short(b"k"), UNDEF]])),
            Reason::BadWord,
        ),
        (
            "a pair that has a key and no value",
            Box::new(|s| s.rec(0x31, 2, &[&[0, short(b"k")]])),
            Reason::BadWord,
        ),
        (
            "a record that ends in the middle of its layout",
            Box::new(|s| s.call(2, 1, &[&[UNDEF]])),
            Reason::BadWord,
        ),
    ];
    for (what, damage, reason) in cases {
        let mut s = S::new();
        s.entity(12, 0, short(b"cb"), &[int(2)]);
        s.entity(3, 0, UNDEF, &[]);
        s.w.blob(5, b"x");
        let at = damage(&mut s);
        let (got, word) = error_of_case(s.words(), what);
        assert_eq!(got, reason, "{what}");
        assert!(
            word >= at,
            "{what}: the error stands at word {word}, before the record at {at}"
        );
    }
}

/// A sub-kind this reader does not know is counted, shown by its number and
/// decoded past; the stream is then not fully understood.
#[test]
fn an_unknown_sub_kind_is_visible_and_decoding_goes_on() {
    type Case = (&'static str, Box<dyn Fn(&mut S)>);
    let cases: Vec<Case> = vec![
        (
            "host_write sub-kind 40",
            Box::new(|s| {
                s.rec(0x3b, 40, &[&[obj(3, 2), UNDEF, 5, 6, 7]]);
            }),
        ),
        (
            "host_get sub-kind 9",
            Box::new(|s| {
                s.rec(0x3c, 9, &[&[1, 2]]);
            }),
        ),
        (
            "host_read sub-kind 30",
            Box::new(|s| {
                s.rec(0x39, 30, &[&[1, 2, 3]]);
            }),
        ),
        (
            "host_callback sub-kind 77",
            Box::new(|s| {
                s.rec(0x38, 77, &[&[1]]);
            }),
        ),
        (
            "host_label sub-kind 9",
            Box::new(|s| {
                s.rec(0x3a, 9, &[&[5]]);
            }),
        ),
        (
            "host_enter sub-kind 8",
            Box::new(|s| {
                s.rec(0x34, 8, &[&[5]]);
                s.rec(0x35, 0, &[&[UNDEF]]);
            }),
        ),
        (
            "host_call sub-kind 40",
            Box::new(|s| {
                s.call(40, 1, &[&[5]]);
                s.ret(0, 1, &[&[UNDEF]]);
            }),
        ),
    ];
    for (what, unknown) in cases {
        let mut s = S::new();
        s.entity(12, 0, short(b"cb"), &[int(2)]);
        unknown(&mut s);
        // Decoding goes on: this entity is checked and counted after it.
        s.entity(3, 0, UNDEF, &[]);
        let words = s.words();
        let (v, report) = read(words);
        assert!(report.error.is_none(), "{what}: {:?}", report.error);
        assert_eq!(v.outside_inputs.entities, 2, "{what}");
        assert!(!v.whole, "{what}");
        assert_eq!(v.unknown_records, 1, "{what}");
        let failure = v.first_failure.as_ref().unwrap();
        assert_eq!(failure.condition, 5, "{what}: {v:#?}");
        assert!(
            failure.message.contains(what.split_once(' ').unwrap().1)
                && failure.message.contains("older than the recording"),
            "{what}: {}",
            failure.message
        );
    }
    // A kind that is reserved, and a kind that exists nowhere.
    for kind in [0x3e, 0x3f] {
        let mut s = S::new();
        s.rec(kind, 0, &[&[1, 2]]);
        let (v, report) = read(s.words());
        assert!(report.error.is_none(), "{kind:#x}: {:?}", report.error);
        let failure = v.first_failure.as_ref().unwrap();
        assert!(
            failure
                .message
                .contains(&format!("record kind {kind:#04x}")),
            "{}",
            failure.message
        );
    }
}

/// A `not kept` cell is the recording's way of saying a value was not held.
/// The verdict names it apart from the control flow: the stream stays whole,
/// the inputs are not held, and the marks are counted by their reason.
#[test]
fn values_not_held_are_counted_by_reason_and_leave_the_control_flow_whole() {
    for reason in 1..=9u8 {
        let mut s = S::new();
        s.entity(12, 0, short(b"cb"), &[int(2)]);
        let at = s.w.next_index();
        s.call(2, 1, &[&[UNDEF, UNDEF, 2, int(1), not_kept(reason, 12)]]);
        s.ret(0, 1, &[&[UNDEF]]);
        let (v, report) = read(s.words());
        assert!(
            report.error.is_none(),
            "reason {reason}: {:?}",
            report.error
        );
        assert!(v.whole, "reason {reason}: {v:#?}");
        let i = &v.inputs;
        assert_eq!((i.state, i.held), ("not_held", false), "reason {reason}");
        assert_eq!(i.marked, 1, "reason {reason}");
        let mut counts = [0u64; 10];
        counts[usize::from(reason) - 1] = 1;
        assert_eq!(i.marks_by_reason.to_array(), counts, "reason {reason}");
        assert_eq!(i.first_mark, Some((at + 5, reason)), "reason {reason}");
        assert!(i.reasons.iter().any(|r| r.contains("not held")), "{i:#?}");
        // The old count stays: reasons 1, 2, 3 and 8 name a value the
        // recording could have kept.
        let lost = u64::from(matches!(reason, 1 | 2 | 3 | 8));
        assert_eq!(v.outside_inputs.values_lost, lost, "reason {reason}");
    }
    // A buffer block that was not kept says it in its flags, and counts too.
    // Reason 10, not watched, is only ever a buffer's.
    for reason in 1..=10u64 {
        let mut s = S::new();
        let buffer = s.entity(6, 0, UNDEF, &[]);
        s.rec(0x36, 2 << 42 | buffer, &[&[0, 65536, reason]]);
        let (v, _) = read(s.words());
        assert!(v.whole, "reason {reason}: {v:#?}");
        let mut counts = [0u64; 10];
        counts[reason as usize - 1] = 1;
        assert_eq!(
            v.inputs.marks_by_reason.to_array(),
            counts,
            "buffer reason {reason}"
        );
        assert_eq!(v.inputs.state, "not_held", "buffer reason {reason}");
    }
}

/// Every mark is counted under its own reason, and the first one is named by
/// word.
#[test]
fn marks_are_counted_by_reason_across_the_stream() {
    let mut s = S::new();
    s.entity(12, 0, short(b"cb"), &[int(2)]);
    let mut first = 0;
    for (n, reason) in [4u8, 4, 1, 9, 4, 7, 7, 2].into_iter().enumerate() {
        let at = s.w.next_index();
        if n == 0 {
            first = at + 5;
        }
        s.call(2, 1, &[&[UNDEF, UNDEF, 2, int(1), not_kept(reason, 3)]]);
        s.ret(0, 1, &[&[UNDEF]]);
    }
    let (v, _) = read(s.words());
    assert!(v.whole, "{v:#?}");
    assert_eq!(
        v.inputs.marks_by_reason.to_array(),
        [1, 1, 0, 3, 0, 0, 2, 0, 1, 0]
    );
    assert_eq!(v.inputs.marked, 8);
    assert_eq!(v.inputs.first_mark, Some((first, 4)));
    assert!(
        v.inputs.reasons[0].contains("3 accessor") && v.inputs.reasons[0].contains("2 internal"),
        "{:?}",
        v.inputs.reasons
    );
}

/// A record that holds fewer cells than it counts is a defect of the recording
/// (a cut record names the words left out in its last cell), not damage: the
/// stream decodes and its control flow is whole. The inputs are not held, and
/// the cut is a mark of reason 3.
#[test]
fn a_record_cut_before_its_count_is_whole_in_control_flow_and_not_held_in_inputs() {
    for (name, cells) in [
        // The words ran out with no marker.
        ("no marker", vec![UNDEF, UNDEF, 3, int(1)]),
        // The record ends with the cell that says how many words it left out.
        (
            "a reason 3 cell",
            vec![UNDEF, UNDEF, 3, int(1), not_kept(3, 2)],
        ),
    ] {
        let mut s = S::new();
        s.entity(12, 0, short(b"cb"), &[int(2)]);
        let at = s.w.next_index();
        s.call(2, 1, &[&cells]);
        s.ret(0, 1, &[&[UNDEF]]);
        let (v, report) = read(s.words());
        assert!(report.error.is_none(), "{name}: {:?}", report.error);
        assert!(v.whole, "{name}: {v:#?}");
        assert_eq!(v.inputs.state, "not_held", "{name}");
        assert_eq!(v.inputs.marks_by_reason.too_many, 1, "{name}");
        assert_eq!(v.inputs.marked, 1, "{name}");
        assert!(v.inputs.first_mark.unwrap().0 >= at, "{name}");
        assert_eq!(v.outside_inputs.values_lost, 1, "{name}");
    }
    // Holding exactly the cells it counts, with no cut, is whole and held.
    let mut s = S::new();
    s.entity(12, 0, short(b"cb"), &[int(2)]);
    s.call(2, 1, &[&[UNDEF, UNDEF, 1, int(1)]]);
    s.ret(0, 1, &[&[UNDEF]]);
    let v = whole_verdict(s.words());
    assert_eq!((v.inputs.state, v.inputs.held), ("held", true));
}

/// A stream whose coverage lacks bit 2 can have crossed values unrecorded, so
/// its inputs are not held although its control flow is whole.
#[test]
fn inputs_are_not_held_without_coverage_bit_2() {
    for bits in [0u64, 1, 2, 3, 4, 5, 6, 7] {
        let mut s = S::new();
        s.w.words[4] = bits;
        let (v, _) = read(s.words());
        let covered = bits & 4 != 0;
        assert_eq!(v.inputs.covered, Some(covered), "bits {bits}");
        assert_eq!(v.inputs.held, covered, "bits {bits}: {:#?}", v.inputs);
        if covered {
            assert_eq!(v.inputs.state, "held");
        } else {
            assert_eq!(v.inputs.state, "not_held");
            assert!(
                v.inputs.reasons[0].contains("coverage bit 2"),
                "{:?}",
                v.inputs.reasons
            );
        }
        // Control flow is named apart: it needs bits 0 and 1 only.
        assert_eq!(v.whole, bits & 3 == 3, "bits {bits}: {v:#?}");
    }
}

/// An entity with content of a kind the contract does not describe (flag bit
/// 6), and a buffer shared with a second agent, are inputs the reader cannot
/// hold.
#[test]
fn undescribed_entities_and_shared_buffers_are_not_held() {
    let mut s = S::new();
    s.entity(5, 0x40, UNDEF, &[]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(
        (v.inputs.entities_not_described, v.inputs.shared_buffers),
        (1, 0)
    );
    assert_eq!(v.inputs.marked, 0);
    assert!(v.inputs.reasons[0].contains("flag bit 6"), "{:?}", v.inputs);

    // Own properties the stream says it lacks (flag bit 5) are the same, and
    // counted apart: the content of such an entity is there.
    let mut s = S::new();
    s.entity(4, 0x20, UNDEF, &[]);
    s.entity(13, 0x20, UNDEF, &[]);
    let (v, report) = read(s.words());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(
        (
            v.inputs.own_properties_not_kept,
            v.inputs.entities_not_described
        ),
        (2, 0)
    );
    assert_eq!(
        v.inputs.reasons,
        ["2 entities have own properties the stream does not have (flag bit 5)"]
    );

    // A shared buffer is no mark in itself: one agent can hold a
    // `SharedArrayBuffer` and race with nobody. The mark is the `host_read` of
    // kind 7 where it becomes visible to a second agent.
    let mut s = S::new();
    s.entity(6, 1, UNDEF, &[]);
    s.entity(3, 1, UNDEF, &[]);
    let v = whole_verdict(s.words());
    assert_eq!(v.inputs.state, "held", "{:?}", v.inputs);
    assert_eq!(v.inputs.shared_buffers, 0);
    let mut s = S::new();
    let buffer = s.entity(6, 1, UNDEF, &[]);
    s.rec(0x39, 7, &[&[obj(6, buffer), int(5)]]);
    let (v, _) = read(s.words());
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.inputs.state, "not_held");
    assert_eq!(
        (v.inputs.entities_not_described, v.inputs.shared_buffers),
        (0, 1)
    );
    assert!(
        v.inputs.reasons[0].contains("second agent"),
        "{:?}",
        v.inputs
    );

    // A buffer that is not shared and has no flag 6 holds.
    let mut s = S::new();
    s.entity(6, 0x10, UNDEF, &[]);
    s.entity(3, 0, UNDEF, &[]);
    assert_eq!(whole_verdict(s.words()).inputs.state, "held");
}

/// Held is not told of a stream nobody read to its end, and a stream that
/// cannot be read is not held.
#[test]
fn inputs_are_pending_until_the_stream_is_read_to_its_end() {
    let mut s = S::new();
    let cb = s.entity(12, 0, short(b"cb"), &[int(2)]);
    for _ in 0..40 {
        s.call(2, cb, &[&[UNDEF, UNDEF, 0]]);
        s.ret(0, cb, &[&[UNDEF]]);
    }
    let words = s.words();
    let (_disk, reader) = whole(words);
    let report = reader.build(Some(Duration::ZERO)).unwrap();
    assert!(!report.reached_end);
    let before = reader.verdict(Some(Duration::ZERO)).unwrap();
    assert_eq!(before.inputs.state, "pending", "{:#?}", before.inputs);
    assert!(!before.inputs.held);
    reader.build(None).unwrap();
    let after = reader.verdict(None).unwrap();
    assert_eq!((after.inputs.state, after.inputs.held), ("held", true));
}

/// The crossings stand between the instructions of the frames that make
/// them, and the walk through them is the walk without them.
#[test]
fn crossings_inside_a_host_call_of_wasm_leave_the_walk_alone() {
    let mut w = World::new();
    w.w.words[4] = 7;
    let fns = w.define_js(vec![func(vec![i(Smi(1)), i(Return)])]);
    let js = fns[0];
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
            if n == 1 {
                w.w.record(0x30, 1, &[descriptor(12, 0, 2), short(b"cb"), int(2)]);
                w.w.record(0x30, 2, &[descriptor(1, 0, 0), UNDEF]);
            }
            w.w.record(0x32, 2 << 42 | 1, &[obj(1, 2), short(b"go"), 0]);
            w.w.record(0x34, 1, &[UNDEF, UNDEF, 0]);
            let r = w.js_call(js, 2, NO_CALLER, 0).map(|_| ());
            w.w.record(0x35, 0, &[int(1)]);
            w.w.record(0x33, 1, &[int(1)]);
            r
        })],
    );
    let _ = w.call_export(1, 1);
    agrees("crossings in a host call", w);
}

/// Checkpoints stand inside groups and inside open crossings; a build in
/// slices of no time ends where a single build does.
#[test]
fn an_index_in_slices_keeps_what_it_knows_of_the_inputs() {
    let mut s = S::new();
    let cb = s.entity(12, 0, short(b"cb"), &[int(2)]);
    // Marks and entities the verdict of the inputs counts, early, so that every
    // later checkpoint has to carry them.
    s.entity(5, 0x40, UNDEF, &[]);
    s.entity(4, 0x20, UNDEF, &[]);
    s.entity(4, 0x20, UNDEF, &[]);
    let shared = s.entity(6, 1, UNDEF, &[]);
    // Shared memory that a second agent can see, and crossings the recorder
    // dropped.
    s.rec(0x39, 7, &[&[obj(6, shared), int(1)]]);
    s.rec(0x39, 11, &[&[3]]);
    s.rec(0x39, 11, &[&[2]]);
    let marks_at = s.w.next_index();
    s.call(
        2,
        cb,
        &[&[
            UNDEF,
            UNDEF,
            3,
            not_kept(5, 1),
            not_kept(5, 2),
            not_kept(9, 3),
        ]],
    );
    s.ret(0, cb, &[&[UNDEF]]);
    for round in 0..40u64 {
        let a = s.entity(3, 0, UNDEF, &[]);
        let b = s.entity(3, 0, UNDEF, &[]);
        s.rec(
            0x31,
            a,
            &[&[0, short(b"to"), obj(3, b), short(b"me"), obj(3, a)]],
        );
        s.call(2, cb, &[&[UNDEF, UNDEF, 1, obj(3, a)]]);
        s.rec(0x34, 1, &[&[UNDEF, UNDEF, 0]]);
        s.w.record(0x02, 0, &[round]);
        s.rec(0x35, 0, &[&[UNDEF]]);
        s.ret(0, cb, &[&[obj(3, b)]]);
    }
    let words = s.words();
    let (disk_one, one) = whole(words.clone());
    let wanted = {
        let report = one.build(None).unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        one.verdict(None).unwrap()
    };
    assert!(wanted.whole, "{wanted:#?}");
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
    assert!(calls > 30, "{calls} slices");
    let got = sliced.verdict(None).unwrap();
    assert_eq!(got.outside_inputs, wanted.outside_inputs);
    assert_eq!(got.outside_inputs.entities, 85);
    // What the verdict of the inputs counts is the same after any number of
    // slices, and it is what was written.
    assert_eq!(got.inputs, wanted.inputs);
    assert_eq!(
        got.inputs.marks_by_reason.to_array(),
        [0, 0, 0, 0, 2, 0, 0, 0, 1, 0]
    );
    assert_eq!(got.inputs.first_mark, Some((marks_at + 4, 5)));
    assert_eq!(
        (got.inputs.entities_not_described, got.inputs.shared_buffers),
        (1, 1)
    );
    assert_eq!(got.inputs.own_properties_not_kept, 2);
    assert_eq!(got.inputs.crossings_dropped, 5);
    assert_eq!(got.outside_inputs.open_crossings, 0);
    drop((disk_one, disk_two));
}

/// A stream a killed producer left inside a crossing has open crossings, and
/// the verdict counts them; they are no damage.
#[test]
fn crossings_left_open_are_counted() {
    let mut s = S::new();
    let cb = s.entity(12, 0, short(b"cb"), &[int(2)]);
    for _ in 0..50 {
        s.call(2, cb, &[&[UNDEF, UNDEF, 0]]);
        s.rec(0x34, 1, &[&[UNDEF, UNDEF, 0]]);
    }
    let words = s.words();
    let (v, report) = read(words.clone());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.outside_inputs.open_crossings, 100);
    // Its process went away inside page code, and that of an ended stream or of
    // one with no crossing open did not.
    assert!(!v.ended_in_page_code);
    let mut closed = S::new();
    closed.rec(0x34, 1, &[&[UNDEF, UNDEF, 0]]);
    closed.rec(0x35, 0, &[&[UNDEF]]);
    for (words, inside) in [(words, true), (closed.words(), false)] {
        let disk = Disk::new();
        disk.write(&[StreamSpec::new(1, words, "producer_gone")], true);
        let v = open(&disk, 1).verdict(None).unwrap();
        assert!(v.whole, "{v:#?}");
        assert_eq!(v.ended_in_page_code, inside, "{v:#?}");
    }
}

/// A crossing is not limited in size: a group of tens of thousands of
/// entities and a deeply nested run of crossings decode with the memory of
/// one record at a time.
#[test]
fn a_crossing_of_any_size_is_read_one_record_at_a_time() {
    let mut s = S::new();
    let cb = s.entity(12, 0, short(b"cb"), &[int(2)]);
    let n = 30_000u64;
    for k in 0..n {
        let e = s.entity(3, 0, UNDEF, &[]);
        s.rec(
            0x31,
            e,
            &[&[0, short(b"next"), obj(3, e + 1 - (k + 1 == n) as u64)]],
        );
    }
    s.call(2, cb, &[&[UNDEF, UNDEF, 1, obj(3, cb + 1)]]);
    for _ in 0..3_000 {
        s.rec(0x34, 1, &[&[UNDEF, UNDEF, 0]]);
    }
    for _ in 0..3_000 {
        s.rec(0x35, 0, &[&[UNDEF]]);
    }
    s.ret(0, cb, &[&[UNDEF]]);
    let v = whole_verdict(s.words());
    assert_eq!(v.outside_inputs.entities, n + 1);
    assert_eq!(v.outside_inputs.crossings, 3_001);
}
