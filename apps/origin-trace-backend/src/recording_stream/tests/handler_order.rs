//! The order of a function's handler table. V8 lists a range that encloses
//! others before the ranges nested in it and takes, for the offset an exception
//! left a frame at, the last range that covers it: the innermost. The first
//! reading of the table took the first covering range, the outermost, and
//! refused 74 of the streams V8's own tests wrote.
use super::{
    cases::agrees,
    decode::decode,
    js_ref::{JI::*, func, i},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::error::Reason;

/// `f` has a handler for its whole body (outer) and one for the call inside it
/// (inner). The two handlers are given in the order that is wrong for V8, so
/// the encoder has to put them in V8's order. `inner_throws` chooses which call
/// throws: the one inside the inner range, or the one only the outer range
/// covers.
fn nested_world(inner_throws: bool) -> World {
    let mut w = World::new();
    let (inside, after) = if inner_throws { (1, 2) } else { (2, 1) };
    let mut f = func(vec![
        i(Label(0)),
        i(Ldar(0)),
        i(Label(1)),
        i(CallFn(inside)),
        i(Label(2)),
        i(CallFn(after)),
        i(Label(3)),
        i(Return),
        i(Label(4)),
        i(Smi(40)),
        i(Return),
        i(Label(5)),
        i(Smi(50)),
        i(Return),
    ]);
    f.handlers.push((1, 2, 4));
    f.handlers.push((0, 3, 5));
    let thrower = func(vec![i(Throw)]);
    let quiet = func(vec![i(Smi(5)), i(Return)]);
    let fns = w.define_js(vec![f, thrower, quiet]);
    let _ = w.js_call(fns[0], 2, NO_CALLER, 0);
    w
}

/// The word of the first `js_catch` record: walks the records by their sizes,
/// so no data word is taken for a header.
fn js_catch_at(words: &[u64]) -> usize {
    let mut at = 0;
    while at < words.len() {
        let word = words[at];
        // A header has bit 63 and not bit 62 (an entry word has both, a
        // decision word neither).
        if word >> 62 == 0b10 {
            if (word >> 56) & 0x3f == 0x14 {
                return at;
            }
            at += 1 + ((word >> 48) & 0xff) as usize;
        } else {
            at += 1;
        }
    }
    panic!("the stream has no js_catch");
}

fn handler_of(words: &[u64]) -> u64 {
    words[js_catch_at(words)] & ((1 << 48) - 1)
}

#[test]
fn a_nested_handler_range_catches_in_the_innermost() {
    agrees("the call inside the inner range throws", nested_world(true));
    agrees(
        "a call only the outer range covers throws",
        nested_world(false),
    );
}

/// The inner handler and the outer one are two different places, and a stream
/// that names the outer one for a throw the inner range covers is refused,
/// where one that names the inner one is the stream of V8.
#[test]
fn a_catch_that_names_the_outer_handler_for_an_inner_throw_is_refused() {
    let (inner, _) = nested_world(true).finish();
    let (outer, _) = nested_world(false).finish();
    let (inner_handler, outer_handler) = (handler_of(&inner), handler_of(&outer));
    assert_ne!(inner_handler, outer_handler);

    let ok = decode(inner.clone());
    assert!(ok.is_end(), "{:?}", ok.status);

    let mut wrong = inner;
    let at = js_catch_at(&wrong);
    wrong[at] = wrong[at] & !((1 << 48) - 1) | outer_handler;
    let refused = decode(wrong);
    assert_eq!(
        refused.reason(),
        Some(Reason::Desync),
        "{:?}",
        refused.status
    );
    assert!(
        refused
            .failed()
            .unwrap()
            .to_string()
            .contains("does not cover"),
        "{:?}",
        refused.status
    );

    // The other way round: the throw only the outer range covers, and a
    // stream that names the inner handler.
    let mut wrong = outer;
    let at = js_catch_at(&wrong);
    wrong[at] = wrong[at] & !((1 << 48) - 1) | inner_handler;
    let refused = decode(wrong);
    assert_eq!(
        refused.reason(),
        Some(Reason::Desync),
        "{:?}",
        refused.status
    );
}
