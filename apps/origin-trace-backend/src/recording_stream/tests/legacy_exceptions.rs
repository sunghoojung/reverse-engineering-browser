//! Legacy exceptions (`try`, `catch`, `catch_all`, `rethrow` and `delegate`),
//! written word by word. The streams are the ones V8 writes for the hand
//! scenarios `hand_legacy_exceptions` and `hand_legacy_nest` of the Wasm lane
//! (`tools/wasm-flow/golden.py`), whose items its cctest compares with real V8.
//!
//! The rule for a `try` closed by `delegate` is the one V8 and the golden scenarios of the Wasm lane follow
//! (`hand_legacy_exceptions` and `hand_legacy_nest` of `tools/wasm-flow`, and
//! the independent model of the second review of #632), not the older
//! sentence of the contract that said a delegate appends no landing of its
//! own:
//!
//! - the `wasm_land` of an exception a delegate forwards names the delegate's
//!   own `try`, with the frames removed above it;
//! - the symbol that follows belongs to the `try` the delegate names: its
//!   width is that `try`'s clause count, and it says which clause takes the
//!   exception, or how many there are for none;
//! - a delegate to the caller has no symbol, and the frame goes with the next
//!   `wasm_unwind`, which counts it.
//!
//! The expected order of instructions is derived here from the program and
//! the rule, not from the reader.
use super::{
    jspi::{Step, expect as decoded, refused},
    reference::NO_CALLER,
    writer::{Writer, fn_ref},
};

const TRY: &[u8] = &[0x06, 0x40];
const CATCH_ALL: &[u8] = &[0x19];
const END: &[u8] = &[0x0b];

fn catch(tag: u8) -> Vec<u8> {
    vec![0x07, tag]
}
fn throw(tag: u8) -> Vec<u8> {
    vec![0x08, tag]
}
fn delegate(depth: u8) -> Vec<u8> {
    vec![0x18, depth]
}
fn call(function: u8) -> Vec<u8> {
    vec![0x10, function]
}

/// A module of `() -> ()` functions with two tags, and the module offset of
/// each of their instructions (the final `end` of each body included).
struct Raw {
    bytes: Vec<u8>,
    offsets: Vec<Vec<u32>>,
}

fn leb(out: &mut Vec<u8>, mut v: usize) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn raw(bodies: &[Vec<Vec<u8>>]) -> Raw {
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    out.extend_from_slice(&[1, 4, 1, 0x60, 0, 0]);
    out.push(3);
    let mut section = Vec::new();
    leb(&mut section, bodies.len());
    section.extend(std::iter::repeat_n(0, bodies.len()));
    leb(&mut out, section.len());
    out.extend_from_slice(&section);
    // Two tags of type 0.
    out.extend_from_slice(&[13, 5, 2, 0, 0, 0, 0]);
    let mut code = Vec::new();
    leb(&mut code, bodies.len());
    let mut relative = Vec::new();
    for body in bodies {
        let mut bytes = vec![0u8];
        let mut at = Vec::new();
        for instruction in body.iter().map(Vec::as_slice).chain([END]) {
            at.push(bytes.len() as u32);
            bytes.extend_from_slice(instruction);
        }
        leb(&mut code, bytes.len());
        relative.push((code.len() as u32, at));
        code.extend_from_slice(&bytes);
    }
    out.push(10);
    leb(&mut out, code.len());
    let base = out.len() as u32;
    out.extend_from_slice(&code);
    let offsets = relative
        .into_iter()
        .map(|(start, at)| at.into_iter().map(|o| base + start + o).collect())
        .collect();
    Raw {
        bytes: out,
        offsets,
    }
}

struct Run {
    w: Writer,
    offsets: Vec<Vec<u32>>,
    inst: u32,
}

impl Run {
    fn new(bodies: &[Vec<Vec<u8>>]) -> Self {
        let module = raw(bodies);
        let mut w = Writer::new();
        let m = w.module(&module.bytes);
        let inst = w.instance(m, &[]);
        Self {
            w,
            offsets: module.offsets,
            inst,
        }
    }
    fn at(&self, func: u32, ordinal: usize) -> Step {
        (self.inst, func, self.offsets[func as usize][ordinal])
    }
    fn enter(&mut self, func: u32) {
        self.w
            .record(0x22, fn_ref(self.inst, func), &[NO_CALLER as u64]);
        self.w.bit(true);
    }
    /// The landing at the `try` that is instruction `ordinal` of `func`.
    fn land(&mut self, func: u32, ordinal: usize, removed: u64) {
        let offset = self.at(func, ordinal).2 as u64;
        self.w
            .record(0x26, fn_ref(self.inst, func), &[offset, removed]);
    }
    fn unwind(&mut self, frames: u64) {
        self.w.record(0x27, frames, &[]);
    }
    fn words(mut self) -> Vec<u64> {
        self.w.end(2);
        self.w.finish()
    }
}

/// The decode ends at the end of the stream, in the order of steps the
/// program and the rule give, and no frame is left: a landing that is not
/// read as the stream writes it would stop the decode early with frames still
/// on the stack.
fn expect(name: &str, words: Vec<u64>, steps: &[Step]) {
    let got = decoded(name, words, steps);
    assert_eq!(got.frames_left, 0, "{name}: a frame is left");
}

fn body(parts: &[&[u8]]) -> Vec<Vec<u8>> {
    parts.iter().map(|p| p.to_vec()).collect()
}

/// `try (try (try throw 0 delegate 1) catch 1 end) catch 0 end`: the delegate
/// skips the middle `try`, and the outer one takes the exception.
#[test]
fn a_delegate_skips_the_try_between_and_the_symbol_is_the_target_s() {
    let b = body(&[
        TRY,
        TRY,
        TRY,
        &throw(0),
        &delegate(1),
        &catch(1),
        END,
        &catch(0),
        END,
    ]);
    // Instructions: 0 try, 1 try, 2 try, 3 throw, 4 delegate, 5 catch, 6 end,
    // 7 catch, 8 end, 9 the function's end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    // The landing names the delegate's try (instruction 2); the outer try has
    // one clause, so the symbol is one decision: clause 0.
    r.land(0, 2, 0);
    r.w.symbol(1, 0);
    let steps = [
        r.at(0, 0),
        r.at(0, 1),
        r.at(0, 2),
        r.at(0, 3),
        // The clause of `catch 0` continues after the `catch`.
        r.at(0, 8),
        r.at(0, 9),
    ];
    expect("delegate 1", r.words(), &steps);
}

/// `try (try throw 0 delegate 0) catch_all end`: the nearest enclosing `try`.
#[test]
fn a_delegate_to_the_try_that_holds_it_lands_in_its_catch_all() {
    let b = body(&[TRY, TRY, &throw(0), &delegate(0), CATCH_ALL, END]);
    // 0 try, 1 try, 2 throw, 3 delegate, 4 catch_all, 5 end, 6 function end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 1, 0);
    r.w.symbol(1, 0);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 2), r.at(0, 5), r.at(0, 6)];
    expect("delegate 0 to a catch_all", r.words(), &steps);
}

/// The symbol is as wide as the clauses of the `try` the delegate names, not
/// of the delegate's own `try`, which has none: three clauses are two
/// decisions.
#[test]
fn the_symbol_of_a_delegate_is_as_wide_as_the_clauses_of_its_target() {
    let b = body(&[
        TRY,
        TRY,
        &throw(0),
        &delegate(0),
        &catch(1),
        &catch(0),
        CATCH_ALL,
        END,
    ]);
    // 0 try, 1 try, 2 throw, 3 delegate, 4 catch 1, 5 catch 0, 6 catch_all,
    // 7 end, 8 function end. The exception has tag 0: clause 1 takes it.
    let mut r = Run::new(std::slice::from_ref(&b));
    r.enter(0);
    r.land(0, 1, 0);
    r.w.symbol(2, 1);
    let steps = [
        r.at(0, 0),
        r.at(0, 1),
        r.at(0, 2),
        // The clause is the second one: it goes on after `catch 0`, whose
        // empty body falls into `catch_all`, which goes past the `end`.
        r.at(0, 6),
        r.at(0, 8),
    ];
    expect("clause 1 of 3", r.words(), &steps);
    // The third clause, `catch_all`, is the symbol 2.
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 1, 0);
    r.w.symbol(2, 2);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 2), r.at(0, 7), r.at(0, 8)];
    expect("clause 2 of 3", r.words(), &steps);
}

/// No clause of the target takes the exception: the symbol is the number of
/// clauses, and the exception goes on from the frame, which the next
/// `wasm_unwind` removes.
#[test]
fn a_delegate_whose_target_has_no_clause_for_it_goes_on() {
    let b = body(&[TRY, TRY, &throw(0), &delegate(0), &catch(1), END]);
    // 0 try, 1 try, 2 throw, 3 delegate, 4 catch 1, 5 end, 6 function end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 1, 0);
    r.w.symbol(1, 1);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 2)];
    expect("no clause", r.words(), &steps);
}

/// `try throw 0 delegate 0`: forwarded to the caller. The landing is the
/// delegate's own `try`, no symbol follows, and the `wasm_unwind` of the same
/// frame follows the landing.
#[test]
fn a_delegate_to_the_caller_has_no_symbol_and_its_frame_is_unwound() {
    let b = body(&[TRY, &throw(0), &delegate(0)]);
    // 0 try, 1 throw, 2 delegate, 3 function end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 0, 0);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1)];
    expect("to the caller", r.words(), &steps);
}

/// The delegate that names the function skips every `try` around it, even a
/// `catch_all`.
#[test]
fn a_delegate_to_the_caller_skips_the_try_around_it() {
    let b = body(&[TRY, TRY, &throw(0), &delegate(1), CATCH_ALL, END]);
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 1, 0);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 2)];
    expect("delegate 1 to the caller", r.words(), &steps);
}

/// The exception comes from a callee: the landing removes it, and the symbol
/// still belongs to the target. For the caller, the one `wasm_unwind` counts
/// the frame of the delegate and no frame twice.
#[test]
fn a_delegate_catches_what_a_callee_threw_and_counts_the_frames_it_removes() {
    let caller = body(&[TRY, TRY, &call(1), &delegate(0), CATCH_ALL, END]);
    let callee = body(&[&throw(0)]);
    // Caller: 0 try, 1 try, 2 call, 3 delegate, 4 catch_all, 5 end, 6 end.
    // Callee: 0 throw, 1 end.
    let mut r = Run::new(&[caller.clone(), callee.clone()]);
    r.enter(0);
    r.w.bit(true);
    r.land(0, 1, 1);
    r.w.symbol(1, 0);
    let steps = [
        r.at(0, 0),
        r.at(0, 1),
        r.at(0, 2),
        r.at(1, 0),
        r.at(0, 5),
        r.at(0, 6),
    ];
    expect("a callee threw, the target catches", r.words(), &steps);

    // To the caller of the function: both frames go with one `wasm_unwind`
    // that counts the frame of the delegate too.
    let caller = body(&[TRY, &call(1), &delegate(0)]);
    let mut r = Run::new(&[caller, callee]);
    r.enter(0);
    r.w.bit(true);
    r.land(0, 0, 1);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(1, 0)];
    expect("a callee threw, to the caller", r.words(), &steps);

    // Two frames in one run: the unwind that counts only the frame left after
    // the landing is right, one that counts the removed callee too is not.
    let caller = body(&[TRY, &call(1), &delegate(0)]);
    let callee = body(&[&throw(0)]);
    let mut r = Run::new(&[caller, callee]);
    r.enter(0);
    r.w.bit(true);
    r.land(0, 0, 1);
    r.unwind(2);
    refused(
        "an unwind of two frames",
        "removes 2 frames and the run on top of the stack holds 1",
        r.words(),
    );
}

/// A delegate must name a `try` or the function.
#[test]
fn a_delegate_that_names_a_block_is_refused() {
    let block: &[u8] = &[0x02, 0x40];
    let b = body(&[block, TRY, &delegate(0), END]);
    let mut r = Run::new(&[b]);
    r.enter(0);
    refused(
        "a delegate to a block",
        "a delegate names a label that is not a try",
        r.words(),
    );
}

/// The clause a landing takes is the one the symbol names, at the width that
/// holds 0 to the number of clauses; the number itself is no clause.
#[test]
fn a_legacy_try_takes_the_clause_its_symbol_names() {
    // try throw 0 catch 0 end: one clause, taken.
    let mut r = Run::new(&[body(&[TRY, &throw(0), &catch(0), END])]);
    r.enter(0);
    r.land(0, 0, 0);
    r.w.symbol(1, 0);
    // 0 try, 1 throw, 2 catch, 3 end, 4 function end.
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 3), r.at(0, 4)];
    expect("one clause", r.words(), &steps);

    // try throw 1 catch 0 catch_all end: two clauses, the second takes it,
    // and a symbol of two clauses is two decisions.
    let mut r = Run::new(&[body(&[TRY, &throw(1), &catch(0), CATCH_ALL, END])]);
    r.enter(0);
    r.land(0, 0, 0);
    r.w.symbol(2, 1);
    // 0 try, 1 throw, 2 catch 0, 3 catch_all, 4 end, 5 function end.
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 4), r.at(0, 5)];
    expect("two clauses", r.words(), &steps);

    // try throw 1 catch 0 end: no clause takes it, the symbol is 1, and the
    // frame goes with the next `wasm_unwind`.
    let mut r = Run::new(&[body(&[TRY, &throw(1), &catch(0), END])]);
    r.enter(0);
    r.land(0, 0, 0);
    r.w.symbol(1, 1);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1)];
    expect("no clause", r.words(), &steps);

    // A symbol that is more than the number of clauses is not a stream.
    let mut r = Run::new(&[body(&[TRY, &throw(1), &catch(0), CATCH_ALL, END])]);
    r.enter(0);
    r.land(0, 0, 0);
    r.w.symbol(2, 3);
    refused(
        "a symbol of 3 for 2 clauses",
        "takes clause 3 of 2",
        r.words(),
    );
}

/// `try (try (try throw 0 catch 0 rethrow 0 end) catch 1 nop end) catch_all
/// end`: the `rethrow` in the catch body misses the middle `try`, whose only
/// clause is for another tag, which rethrows it into the outer one. Each
/// landing names the `try` the exception is judged by.
#[test]
fn a_rethrow_goes_to_the_try_around_the_catch_it_is_in() {
    let nop: &[u8] = &[0x01];
    let b = body(&[
        TRY,
        TRY,
        TRY,
        &throw(0),
        &catch(0),
        &[0x09, 0],
        END,
        &catch(1),
        nop,
        END,
        CATCH_ALL,
        END,
    ]);
    // 0 try, 1 try, 2 try, 3 throw, 4 catch 0, 5 rethrow, 6 end, 7 catch 1,
    // 8 nop, 9 end, 10 catch_all, 11 end, 12 function end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    // The throw lands in the innermost try, whose clause 0 takes it.
    r.land(0, 2, 0);
    r.w.symbol(1, 0);
    // The rethrow lands in the middle try, which has no clause for it: the
    // symbol is 1, the number of clauses.
    r.land(0, 1, 0);
    r.w.symbol(1, 1);
    // And in the outer try, whose catch_all takes it.
    r.land(0, 0, 0);
    r.w.symbol(1, 0);
    let steps = [
        r.at(0, 0),
        r.at(0, 1),
        r.at(0, 2),
        r.at(0, 3),
        // The first clause's body is the rethrow.
        r.at(0, 5),
        // The catch_all's body is empty: it goes on at the outer `end`.
        r.at(0, 11),
        r.at(0, 12),
    ];
    expect("rethrow", r.words(), &steps);
}

/// A target that a `delegate` ends hands the exception on the same way: the
/// exception reaches the first target no `delegate` ends, and the landing still
/// names the innermost `try`.
#[test]
fn a_delegate_to_a_try_that_a_delegate_ends_goes_on_to_that_target() {
    // try (try (try throw 0 delegate 0) delegate 0) catch_all end
    let b = body(&[
        TRY,
        TRY,
        TRY,
        &throw(0),
        &delegate(0),
        &delegate(0),
        CATCH_ALL,
        END,
    ]);
    // 0 try, 1 try, 2 try, 3 throw, 4 delegate, 5 delegate, 6 catch_all,
    // 7 end, 8 function end.
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 2, 0);
    // The symbol is the outer try's: one clause, taken.
    r.w.symbol(1, 0);
    let steps = [
        r.at(0, 0),
        r.at(0, 1),
        r.at(0, 2),
        r.at(0, 3),
        r.at(0, 7),
        r.at(0, 8),
    ];
    expect("a chain to a try", r.words(), &steps);

    // try (try (try throw 0 delegate 0) delegate 0) delegate 0: the chain
    // ends at the caller, and no symbol follows.
    let b = body(&[
        TRY,
        TRY,
        TRY,
        &throw(0),
        &delegate(0),
        &delegate(0),
        &delegate(0),
    ]);
    let mut r = Run::new(&[b]);
    r.enter(0);
    r.land(0, 2, 0);
    r.unwind(1);
    let steps = [r.at(0, 0), r.at(0, 1), r.at(0, 2), r.at(0, 3)];
    expect("a chain to the caller", r.words(), &steps);
}
