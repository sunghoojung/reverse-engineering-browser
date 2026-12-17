//! Wasm calls JavaScript, which calls Wasm back. A page VM does this all the
//! time, and every decision of the stream has one owner: the frame that is
//! running when the bit is taken. Nothing in the stream marks where one
//! frame's decisions stop and the next one's start, so the reader has to know
//! from the code it walks, and a bit given to the wrong neighbour must show.
//!
//! The shape: Wasm function A decides, calls the JavaScript import; the
//! JavaScript decides, calls Wasm function B; B decides and returns (or traps);
//! the JavaScript decides again and returns (or throws); A decides once more.
//! Each of those decisions is a parameter, so the same shape runs under every
//! combination of their values.
//!
//! Three sources agree or the test fails. The reference executor writes the
//! stream and lists every instruction it ran. The expectations below are
//! written out by hand from the parameters: which frame took each decision,
//! and how many instructions each frame ran before the next one took over.
//! The reader's walk is checked against both. Then every pair of adjacent
//! decisions that differ is swapped in the stream, one pair at a time, and the
//! walk must be refused or must show something different.
use super::{
    asm::{Asm, Catch},
    cases::host,
    decode::Collect,
    js_ref::{JI::*, JsFn, func, i},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::{
    code_cache::CodeCache,
    source::MemorySource,
    walk::{Flow, Frame, FrameKind, Prog, Sink, Walker},
    words::{Word, classify},
};

/// Function indexes in the module: the JavaScript import is 0.
const A: u32 = 1;
const B: u32 = 2;
const Z: u32 = 3;
/// The JavaScript function's number, as `define_js` numbers it.
const JS: u32 = 0;

/// Who ran an instruction or took a decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Wasm(u32),
    Js,
}

#[derive(Clone, Copy, Debug)]
enum Tail {
    /// B and the JavaScript return, and A goes on.
    Returns,
    /// B traps after its decision, the JavaScript catches it and decides in
    /// its handler, returns, and A goes on.
    CatchesTrap,
    /// B returns, the JavaScript decides and throws, uncaught: A never goes on.
    Throws,
}

/// The decisions of the shape, as the value each one takes.
#[derive(Clone, Copy, Debug, Default)]
struct Plan {
    a_before: bool,
    js_before: bool,
    b: bool,
    js_after: bool,
    a_after: bool,
    /// Only with `via_z`: Z decides before it calls A and after A comes back
    /// or an exception from A lands in Z.
    z_before: bool,
    z_after: bool,
}

fn plan(k: u32) -> Plan {
    let bit = |n: u32| k >> n & 1 == 1;
    Plan {
        a_before: bit(0),
        js_before: bit(1),
        b: bit(2),
        js_after: bit(3),
        a_after: bit(4),
        z_before: bit(5),
        z_after: bit(6),
    }
}

/// A decision whose two values run different instructions: the `nop` is only
/// there when it is taken.
fn decide(a: Asm, v: bool) -> Asm {
    a.const_(v as i32).if_().nop().end()
}

fn js_function(p: Plan, tail: Tail) -> JsFn {
    let mut ins = vec![
        // The decision before the call: Inc runs when it is not taken.
        i(Smi(p.js_before as i64)),
        i(JumpIfTrue(1)),
        i(Inc),
        i(Label(1)),
        // The call to B, in the range the handler covers.
        i(Label(0)),
        i(CallWasm(1, B)),
        i(Label(2)),
    ];
    let decision = |ins: &mut Vec<_>| {
        ins.extend([
            i(Smi(p.js_after as i64)),
            i(JumpIfTrue(4)),
            i(Inc),
            i(Label(4)),
        ]);
    };
    let mut handlers = Vec::new();
    match tail {
        Tail::Returns => {
            decision(&mut ins);
            ins.push(i(Return));
        }
        Tail::Throws => {
            decision(&mut ins);
            ins.push(i(Throw));
        }
        Tail::CatchesTrap => {
            // B always traps, so the way on past the call is never taken.
            ins.extend([i(Smi(7)), i(Return), i(Label(3))]);
            decision(&mut ins);
            ins.push(i(Return));
            handlers.push((0, 2, 3));
        }
    }
    let mut f = func(ins);
    f.handlers = handlers;
    f
}

/// The world: the executor has run the whole shape and written its stream.
fn world(p: Plan, tail: Tail, via_z: bool) -> World {
    let mut w = World::new();
    let fns = w.define_js(vec![js_function(p, tail)]);
    assert_eq!(fns[0], JS);
    let a = decide(decide(Asm::new(), p.a_before).call(0), p.a_after);
    let mut b = decide(Asm::new(), p.b);
    if matches!(tail, Tail::CatchesTrap) {
        b = b.const_(0).const_(0).div_s().drop_();
    }
    // Z calls A inside a block, in a try that catches everything and leaves
    // the block, so its own decision after the call is the same whether A
    // came back or an exception landed.
    let z = decide(
        decide(Asm::new(), p.z_before)
            .block()
            .try_table(vec![Catch::All(0)])
            .call(A)
            .end()
            .end(),
        p.z_after,
    );
    let m = w.module(1, &[a, b, z], 0);
    let js = fns[0];
    let inst = w.instance(
        m,
        vec![host(move |w, _, _| {
            w.js_call(js, 3, NO_CALLER, 0).map(|_| ())
        })],
    );
    assert_eq!(inst, 1);
    let _ = w.call_export(1, if via_z { Z } else { A });
    w
}

/// Which frame took each decision, in the order the decisions were taken,
/// written by hand from the plan. A JavaScript return leaves one decision of
/// its own, always 0, and the reader reports it as the JavaScript frame's.
/// The bit a Wasm caller reads after a call returns is not a decision of the
/// callee's and is not reported.
fn decisions(p: Plan, tail: Tail, via_z: bool) -> Vec<(Owner, u32)> {
    let (a, b, z, js) = (Owner::Wasm(A), Owner::Wasm(B), Owner::Wasm(Z), Owner::Js);
    let v = |x: bool| x as u32;
    let mut out = Vec::new();
    if via_z {
        out.push((z, v(p.z_before)));
    }
    out.extend([
        (a, v(p.a_before)),
        (js, v(p.js_before)),
        (b, v(p.b)),
        (js, v(p.js_after)),
    ]);
    match tail {
        Tail::Returns | Tail::CatchesTrap => out.extend([(js, 0), (a, v(p.a_after))]),
        // A is gone. Z's `try_table` took its first clause.
        Tail::Throws if via_z => out.push((z, 0)),
        Tail::Throws => {}
    }
    if via_z {
        out.push((z, v(p.z_after)));
    }
    out
}

/// How many instructions each frame ran before the next one took over,
/// counted by hand from the bodies above.
fn runs(p: Plan, tail: Tail, via_z: bool) -> Vec<(Owner, usize)> {
    let (a, b, z, js) = (Owner::Wasm(A), Owner::Wasm(B), Owner::Wasm(Z), Owner::Js);
    let n = |x: bool| x as usize;
    let mut out = Vec::new();
    if via_z {
        // const, if, [nop], end, block, try_table, call.
        out.push((z, 6 + n(p.z_before)));
    }
    // const, if, [nop], end, call.
    out.push((a, 4 + n(p.a_before)));
    // TraceEnter, Smi, JumpIfTrue, [Inc], CallWasm.
    out.push((js, 4 + n(!p.js_before)));
    out.push((
        b,
        match tail {
            // const, if, [nop], end, then the end of the function.
            Tail::Returns | Tail::Throws => 4 + n(p.b),
            // const, if, [nop], end, const, const, and the div_s that traps.
            Tail::CatchesTrap => 6 + n(p.b),
        },
    ));
    // Smi, JumpIfTrue, [Inc], Return or Throw.
    out.push((js, 3 + n(!p.js_after)));
    match tail {
        Tail::Returns | Tail::CatchesTrap => {
            // const, if, [nop], end, then the end of the function.
            out.push((a, 4 + n(p.a_after)));
            if via_z {
                // The try's end, the block's end, const, if, [nop], end, and
                // the end of the function.
                out.push((z, 6 + n(p.z_after)));
            }
        }
        Tail::Throws => {
            if via_z {
                // The landing skips both ends: const, if, [nop], end, and
                // the end of the function.
                out.push((z, 4 + n(p.z_after)));
            }
        }
    }
    out
}

/// What a walk of the stream gave.
struct Seen {
    inner: Collect,
    decisions: Vec<(Owner, u32)>,
}

fn owner(f: &Frame) -> Owner {
    match f.kind {
        FrameKind::Wasm => Owner::Wasm(f.func),
        FrameKind::Js => Owner::Js,
    }
}

impl Sink for Seen {
    fn boundary(&mut self, w: &Walker) -> Flow {
        self.inner.boundary(w)
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        self.inner.run(w, f, from, to)
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        self.inner.insn(w, f)
    }
    fn outcome(&mut self, w: &Walker, f: &Frame, outcome: u32) -> Flow {
        self.decisions.push((owner(f), outcome));
        self.inner.outcome(w, f, outcome)
    }
}

/// The reader's answer for a stream, or why it is not the expected one.
fn judge(
    words: &[u64],
    truth: &[(u32, u32, u32)],
    want: &[(Owner, u32)],
    run_lengths: Option<&[(Owner, usize)]>,
) -> Result<(), String> {
    let codes = CodeCache::new();
    let src = MemorySource(words.to_vec());
    let mut walker = Walker::new(&src, &codes);
    let mut sink = Seen {
        inner: Collect {
            steps: Vec::new(),
            outcomes: Vec::new(),
            turns: 5_000_000,
        },
        decisions: Vec::new(),
    };
    let status = walker.run(&mut sink);
    match status {
        Ok(Prog::End) => {}
        other => return Err(format!("the walk ended with {other:?}")),
    }
    if !walker.frames.is_empty() {
        return Err(format!("{} frames are left", walker.frames.len()));
    }
    if sink.inner.steps != truth {
        let at = sink.inner.steps.iter().zip(truth).position(|(a, b)| a != b);
        return Err(format!(
            "the instructions differ from the executor's: {} against {}, first difference at {at:?}",
            sink.inner.steps.len(),
            truth.len()
        ));
    }
    if sink.decisions != want {
        return Err(format!(
            "the decisions are {:?}, not {want:?}",
            sink.decisions
        ));
    }
    if let Some(want) = run_lengths {
        let mut got: Vec<(Owner, usize)> = Vec::new();
        for &(inst, func, _) in &sink.inner.steps {
            let who = if inst == u32::MAX {
                Owner::Js
            } else {
                Owner::Wasm(func)
            };
            match got.last_mut() {
                Some((last, n)) if *last == who => *n += 1,
                _ => got.push((who, 1)),
            }
        }
        if got != want {
            return Err(format!("the runs are {got:?}, not {want:?}"));
        }
    }
    Ok(())
}

/// Every place a decision sits in the stream, in the order it was taken: the
/// word and the bit in it. A branch word holds its decisions highest first.
fn places(words: &[u64]) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match classify(words[at]) {
            Word::Branch { bits } => out.extend((0..bits).rev().map(|b| (at, b))),
            Word::Header(h) => at += h.count as usize,
            _ => {}
        }
        at += 1;
    }
    out
}

fn taken(words: &[u64], (at, bit): (usize, u32)) -> bool {
    words[at] >> bit & 1 == 1
}

/// The stream of one case and what it must give.
struct Case {
    words: Vec<u64>,
    truth: Vec<(u32, u32, u32)>,
    want: Vec<(Owner, u32)>,
    runs: Vec<(Owner, usize)>,
}

fn case(p: Plan, tail: Tail, via_z: bool) -> Case {
    let (words, truth) = world(p, tail, via_z).finish();
    Case {
        words,
        truth,
        want: decisions(p, tail, via_z),
        runs: runs(p, tail, via_z),
    }
}

fn check(name: &str, p: Plan, tail: Tail, via_z: bool) -> Case {
    let c = case(p, tail, via_z);
    if let Err(why) = judge(&c.words, &c.truth, &c.want, Some(&c.runs)) {
        panic!(
            "{name} {p:?} {tail:?} via_z={via_z}: {why}\n{}",
            super::decode::dump(&c.words)
        );
    }
    c
}

#[test]
fn wasm_calls_javascript_which_calls_wasm_and_each_keeps_its_decisions() {
    for k in 0..32 {
        check("A, JS, B, JS, A", plan(k), Tail::Returns, false);
    }
}

#[test]
fn b_traps_and_the_javascript_catches_it_and_decides() {
    for k in 0..32 {
        check("B traps, JS catches", plan(k), Tail::CatchesTrap, false);
    }
}

#[test]
fn the_javascript_throws_through_a_which_never_decides_again() {
    for k in 0..16 {
        check("JS throws through A", plan(k), Tail::Throws, false);
    }
}

#[test]
fn a_wasm_caller_of_a_decides_before_and_after_whatever_came_back() {
    for k in 0..128 {
        for tail in [Tail::Returns, Tail::CatchesTrap, Tail::Throws] {
            check("Z around A", plan(k), tail, true);
        }
    }
}

/// A bit that belongs to one frame and is read by its neighbour is refused or
/// shows. Where two neighbours took the same value there is nothing to swap.
fn every_swap_shows(name: &str, p: Plan, tail: Tail, via_z: bool) -> usize {
    let c = check(name, p, tail, via_z);
    let places = places(&c.words);
    let mut swapped = 0;
    for pair in places.windows(2) {
        let (first, second) = (pair[0], pair[1]);
        if taken(&c.words, first) == taken(&c.words, second) {
            continue;
        }
        let mut words = c.words.clone();
        words[first.0] ^= 1 << first.1;
        words[second.0] ^= 1 << second.1;
        // The stream stays well formed: the markers are untouched.
        assert_eq!(
            words.iter().zip(&c.words).filter(|(a, b)| a != b).count(),
            if first.0 == second.0 { 1 } else { 2 }
        );
        assert!(
            judge(&words, &c.truth, &c.want, None).is_err(),
            "{name} {p:?} {tail:?} via_z={via_z}: swapping the decisions at {first:?} and {second:?} was not noticed\n{}",
            super::decode::dump(&words)
        );
        swapped += 1;
    }
    swapped
}

#[test]
fn a_decision_moved_to_its_neighbour_is_refused_or_shows() {
    let mut swapped = 0;
    for k in 0..32 {
        swapped += every_swap_shows("A, JS, B, JS, A", plan(k), Tail::Returns, false);
        swapped += every_swap_shows("B traps", plan(k), Tail::CatchesTrap, false);
    }
    for k in 0..16 {
        swapped += every_swap_shows("JS throws", plan(k), Tail::Throws, false);
    }
    for k in (0..128).step_by(3) {
        for tail in [Tail::Returns, Tail::CatchesTrap, Tail::Throws] {
            swapped += every_swap_shows("Z around A", plan(k), tail, true);
        }
    }
    // The cases are not empty of pairs to swap.
    println!("{swapped} swaps of two adjacent decisions were tried");
    assert!(swapped > 500, "only {swapped} swaps were tried");
}
