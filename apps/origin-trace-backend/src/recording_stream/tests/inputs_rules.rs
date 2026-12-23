//! Three rules of the outside input records. The first two are ones that the first
//! reading of the contract left out and that V8's own streams showed:
//!
//! - which functions of the V8 API have `undefined` as the holder in a
//!   `host_get` of kind 5 (`Context::Global`, `Module::GetModuleNamespace`);
//! - which extra words an entity record has when its flag bit 3, content not
//!   recorded, is set (a `Date`, a regular expression and a boxed primitive
//!   have none, a function, a view and a callback keep theirs);
//! - the message an error was made with, behind its name.
//!
//! Each rule has streams that must be read and streams that must be refused.
use super::inputs::{
    FALSE, S, TRUE, UNDEF, double, error_of_case, int, not_kept, obj, read, short, whole_verdict,
};
use crate::recording_stream::error::Reason;

const GET: u8 = 0x3c;
/// Flag bit 3: the content of the entity is not recorded.
const NO_CONTENT: u8 = 0x08;
/// Flag bit 6: the content is of a kind the contract does not describe.
const UNDESCRIBED: u8 = 0x40;

/// A stream with one ordinary object (entity 1) for a get to name.
fn with_object() -> S {
    let mut s = S::new();
    s.entity(3, NO_CONTENT, UNDEF, &[]);
    s
}

/// `host_get` kind 5: the function's name, the holder, the result.
#[test]
fn a_get_of_kind_5_has_an_object_or_undefined_as_the_holder() {
    for (what, holder) in [
        ("a holder that is an object", obj(3, 1)),
        ("Context::Global, which has no holder", UNDEF),
    ] {
        let mut s = with_object();
        s.rec(GET, 5, &[&[short(b"Global"), holder, obj(3, 1)]]);
        let v = whole_verdict(s.words());
        assert_eq!(v.outside_inputs.values_lost, 0, "{what}");
    }
    for (what, holder) in [
        ("an integer", int(1)),
        ("true", TRUE),
        ("false", FALSE),
        ("a string", short(b"Global")),
    ] {
        let mut s = with_object();
        s.rec(GET, 5, &[&[short(b"Global"), holder, obj(3, 1)]]);
        let (reason, _) = error_of_case(s.words(), &format!("a kind 5 get whose holder is {what}"));
        assert_eq!(reason, Reason::BadWord, "{what}");
    }
    // The name stands first, then the holder, then the result.
    let mut s = with_object();
    s.rec(GET, 5, &[&[short(b"Global"), UNDEF]]);
    let (reason, _) = error_of_case(s.words(), "a kind 5 get with no result");
    assert_eq!(reason, Reason::BadWord);
}

/// Only kind 5 may have no holder: the gets of a property, an element, a
/// symbol and the prototype read from an object of the page.
#[test]
fn the_other_gets_still_need_an_object_as_the_holder() {
    for (kind, key) in [
        (1u64, short(b"k")),
        (2, int(2)),
        (3, obj(11, 2)),
        (4, UNDEF),
    ] {
        // Entity 1 is the holder, entity 2 a symbol for the kind that names one.
        let build = |holder: u64| {
            let mut s = with_object();
            s.entity(11, 0, short(b"sym"), &[]);
            s.rec(GET, kind, &[&[holder, key, obj(3, 1)]]);
            s.words()
        };
        whole_verdict(build(obj(3, 1)));
        let (reason, _) = error_of_case(build(UNDEF), &format!("a kind {kind} get with no holder"));
        assert_eq!(reason, Reason::BadWord, "kind {kind}");
    }
}

/// An entity record of `kind` with the flags and the words after its name.
pub(super) fn entity_stream(kind: u8, flags: u8, extra: &[u64]) -> Vec<u64> {
    let mut s = S::new();
    // A view needs a buffer to name.
    s.entity(6, 0, UNDEF, &[]);
    s.entity(kind, flags, short(b"name"), extra);
    s.words()
}

fn read_whole(words: Vec<u64>, what: &str) {
    let (v, report) = read(words);
    assert!(report.error.is_none(), "{what}: {:?}", report.error);
    assert!(v.whole, "{what}: {v:#?}");
}

fn refuse(words: Vec<u64>, what: &str) {
    let (reason, _) = error_of_case(words, what);
    assert_eq!(reason, Reason::BadWord, "{what}");
}

/// A `WebAssembly.Module` and an `Instance` have no content: two cells name the
/// record of the stream that holds them, which must stand before the entity.
#[test]
fn a_wasm_object_names_a_record_the_stream_holds() {
    let named = |records: bool, extra: &[u64]| {
        let mut s = with_object();
        if records {
            let module = s.w.module(b"\0asm\x01\0\0\0");
            s.rec(0x21, 1, &[&[module as u64]]);
        }
        s.entity(10, NO_CONTENT, short(b"Module"), extra);
        s.words()
    };
    for which in [1, 2] {
        let extra = [int(which), int(1)];
        read_whole(named(true, &extra), "a named Wasm object");
        refuse(
            named(false, &extra),
            "a Wasm object whose bytes are nowhere",
        );
    }
    refuse(
        named(true, &[int(1), int(2)]),
        "a module the stream does not hold",
    );
    refuse(named(true, &[int(3), int(1)]), "a Wasm object of no sort");
    refuse(named(true, &[int(1)]), "a Wasm object with no number");
    refuse(
        named(true, &[int(1), int(1), int(1)]),
        "a Wasm object with a third cell",
    );
}

/// One the recorder could not name, as in a light recording, is content the
/// stream lacks.
#[test]
fn a_wasm_object_with_no_record_leaves_the_inputs_not_held() {
    let (v, _) = read(entity_stream(10, UNDESCRIBED, &[]));
    assert_eq!(v.inputs.entities_not_described, 1);
    assert!(!v.inputs.held, "{:?}", v.inputs);
}

/// A `Date`, a regular expression and a boxed primitive made by the page have
/// no content in the stream (bit 3) and no words after the name; those the
/// stream holds the content of have it.
#[test]
fn the_content_cells_of_an_entity_stand_when_bit_3_is_clear_and_only_then() {
    let time = double(1.5);
    let regexp = [short(b"a+b"), short(b"gi"), int(3)];
    let boxed = [int(5)];

    // Content recorded: the cells are there.
    read_whole(entity_stream(10, 0, &time), "a Date with its time value");
    // Every number that is an integer is an `int` cell, and most times are.
    read_whole(
        entity_stream(10, 0, &[int(1_798_000_000_000)]),
        "a Date at a whole millisecond",
    );
    refuse(
        entity_stream(10, 0, &[short(b"now")]),
        "a Date whose time value is no number",
    );
    read_whole(entity_stream(15, 0, &regexp), "a regular expression");
    read_whole(entity_stream(16, 0, &boxed), "a boxed primitive");
    // Content not recorded: the record ends after the name.
    read_whole(entity_stream(10, NO_CONTENT, &[]), "a Date the page made");
    read_whole(
        entity_stream(15, NO_CONTENT, &[]),
        "a regular expression the page made",
    );
    read_whole(
        entity_stream(16, NO_CONTENT, &[]),
        "a boxed primitive the page made",
    );
    // An object of kind 10 that is no Date and whose content the contract does
    // not describe: nothing after the name, and the verdict counts it.
    let (v, report) = read(entity_stream(10, UNDESCRIBED, &[]));
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(v.inputs.entities_not_described, 1, "{v:#?}");

    // Bit 3 clear and the cells missing.
    refuse(entity_stream(10, 0, &[]), "a Date with no time value");
    refuse(
        entity_stream(15, 0, &[]),
        "a regular expression with no cells",
    );
    refuse(entity_stream(16, 0, &[]), "a boxed primitive with no value");
    // Bit 3 set and the cells there.
    refuse(
        entity_stream(10, NO_CONTENT, &time),
        "a Date the page made, with a time value",
    );
    refuse(
        entity_stream(15, NO_CONTENT, &regexp),
        "a regular expression the page made, with its cells",
    );
    refuse(
        entity_stream(16, NO_CONTENT, &boxed),
        "a boxed primitive the page made, with its value",
    );
    // An object of kind 10 whose content is not described has no time value.
    refuse(
        entity_stream(10, UNDESCRIBED, &time),
        "an object of undescribed content, with a time value",
    );
    refuse(
        entity_stream(10, UNDESCRIBED | NO_CONTENT, &time),
        "an object of undescribed content the page made, with a time value",
    );
}

/// What says what a function, a view and a callback are is not content: it
/// stands with bit 3 set, and a record without it is refused.
#[test]
fn the_words_that_say_what_an_entity_is_stand_whatever_bit_3_says() {
    let function = [0x0000_0007_0000_0003u64];
    let view = [obj(6, 1), int(16), int(2)];
    let callback = [int(2)];
    for (what, kind, extra) in [
        ("a function", 2u8, &function[..]),
        ("a view", 7, &view[..]),
        ("a callback", 12, &callback[..]),
    ] {
        for flags in [0, NO_CONTENT] {
            read_whole(
                entity_stream(kind, flags, extra),
                &format!("{what}, flags {flags:#x}"),
            );
            refuse(
                entity_stream(kind, flags, &[]),
                &format!("{what} with none of its words, flags {flags:#x}"),
            );
        }
    }
}

/// The words of a `host_write` of kind 14 after the function's name.
pub(super) fn other_write(cells: &[u64]) -> Vec<u64> {
    let mut s = with_object();
    let name = s.string1(b"MicrotaskQueue::EnqueueMicrotask");
    s.entity(12, 0, short(b"cb"), &[int(12)]);
    s.rec(0x3b, 14, &[&[name], cells]);
    s.words()
}

/// The embedder gives its microtask callback an object of its own and gets it
/// back. The page never sees it, so it is no input that the stream lost.
#[test]
fn the_data_of_an_embedders_microtask_is_no_missing_input() {
    let v = whole_verdict(other_write(&[UNDEF, int(2), not_kept(6, 1)]));
    assert_eq!(v.inputs.marked, 0, "{v:#?}");
    assert!(v.inputs.held, "{v:#?}");
    // Every other value there that is not kept is a mark as before.
    for cells in [
        &[UNDEF, int(2), not_kept(4, 0)][..],
        &[UNDEF, not_kept(6, 1)],
        &[obj(3, 1), int(2), not_kept(6, 1)],
    ] {
        let v = whole_verdict(other_write(cells));
        assert_eq!(v.inputs.marked, 1, "{cells:x?}");
        assert!(!v.inputs.held, "{cells:x?}");
    }
}

/// An error has the message it was made with behind its name. A stream of an
/// older browser has no such cell, and an error of the page never has one.
#[test]
fn an_error_says_the_message_it_was_made_with() {
    let read_error = |flags: u8, extra: &[u64]| {
        let mut s = S::new();
        s.entity(5, flags, short(b"Error"), extra);
        read(s.words())
    };
    for (extra, lost) in [
        (vec![], 0),
        (vec![UNDEF], 0),
        (vec![short(b"bad URL")], 0),
        (vec![not_kept(1, 1)], 1),
    ] {
        let (v, report) = read_error(0, &extra);
        assert!(report.error.is_none(), "{extra:x?}: {:?}", report.error);
        assert_eq!((v.whole, v.inputs.marked), (true, lost), "{extra:x?}");
    }
    for (flags, extra) in [
        (0, vec![int(1)]),
        (0, vec![UNDEF, UNDEF]),
        (NO_CONTENT, vec![UNDEF]),
    ] {
        let (_, report) = read_error(flags, &extra);
        assert!(report.error.is_some(), "{flags} {extra:x?}");
    }
}
