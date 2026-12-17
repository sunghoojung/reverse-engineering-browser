//! The fourteen hand-made cases and six ablation pairs of the Wasm flow
//! prototype, run against the reader.
//!
//! Each case builds a module, runs it in the reference executor and checks
//! that the reader rebuilds the executor's exact instruction list from the
//! stream and the module bytes. Each ablation shows that a part of the
//! contract is needed: two executions that differ leave different streams
//! with it and the same stream without it, so no reader could tell them apart.
use super::{
    asm::{Asm, Catch},
    decode::{decode, dump},
    reference::{Ablate, Bind, Exc, HostFn, NO_CALLER, World},
};
use std::rc::Rc;

pub fn host(f: impl Fn(&mut World, u32, u32) -> Result<(), Exc> + 'static) -> Bind {
    Bind::Host(Rc::new(f) as HostFn)
}

pub struct Spec<'a> {
    pub bodies: &'a [Asm],
    pub imports: u32,
    pub tags: u32,
    pub entry: u32,
    pub fuel: u64,
    pub depth: u32,
    pub ablate: Ablate,
}

pub fn spec(bodies: &[Asm], entry: u32) -> Spec<'_> {
    Spec {
        bodies,
        imports: 0,
        tags: 0,
        entry,
        fuel: u64::MAX,
        depth: 200,
        ablate: Ablate::default(),
    }
}

/// Runs `entry` once on a fresh instance.
pub fn run(s: &Spec, binds: Vec<Bind>) -> World {
    let mut w = World::new();
    w.fuel = s.fuel;
    w.max_depth = s.depth;
    w.ablate = s.ablate;
    let m = w.module(s.imports, s.bodies, s.tags);
    let i = w.instance(m, binds);
    let _ = w.call_export(i, s.entry);
    w
}

/// The reader rebuilds the executor's instructions from the stream.
pub fn agrees(name: &str, w: World) {
    let (words, truth) = w.finish();
    let text = dump(&words);
    let got = decode(words);
    assert!(
        got.is_end(),
        "{name}: the decode ended with {:?}\n{text}",
        got.status
    );
    assert_eq!(
        got.frames_left, 0,
        "{name}: frames are left on the stack\n{text}"
    );
    if got.steps != truth {
        let first = got.steps.iter().zip(&truth).position(|(a, b)| a != b);
        panic!(
            "{name}: decoded {} instructions, executed {}; first difference at {first:?}: {:?} against {:?}\n{text}",
            got.steps.len(),
            truth.len(),
            first.and_then(|i| got.steps.get(i)),
            first.and_then(|i| truth.get(i)),
        );
    }
    assert_eq!(got.step, truth.len() as u64, "{name}: the step count");
}

/// Two variants with different executions: their streams differ, and
/// without `ablate` they are the same.
pub fn needed(name: &str, ablate: Ablate, make: impl Fn(Ablate, char) -> World) {
    let (a, ta) = make(Ablate::default(), 'A').finish_exec();
    let (b, tb) = make(Ablate::default(), 'B').finish_exec();
    assert_ne!(ta, tb, "{name}: the variants are one execution");
    assert_ne!(
        a, b,
        "{name}: the full streams do not tell the variants apart"
    );
    let (a2, _) = make(ablate, 'A').finish_exec();
    let (b2, _) = make(ablate, 'B').finish_exec();
    assert_eq!(
        a2, b2,
        "{name}: the element left out is not what told them apart"
    );
}

fn nobinds() -> Vec<Bind> {
    Vec::new()
}

#[test]
fn c1_empty_loop_interrupted() {
    let body = [Asm::new().loop_().br(0).end()];
    let make = |ablate, v| {
        run(
            &Spec {
                fuel: if v == 'A' { 50 } else { 80 },
                ablate,
                ..spec(&body, 0)
            },
            nobinds(),
        )
    };
    agrees("C1 A", make(Ablate::default(), 'A'));
    agrees("C1 B", make(Ablate::default(), 'B'));
    needed(
        "C1",
        Ablate {
            loop_tick: true,
            ..Ablate::default()
        },
        make,
    );
}

#[test]
fn c2_recursion_overflows() {
    let body = [Asm::new().call(0)];
    let make = |ablate, v| {
        run(
            &Spec {
                depth: if v == 'A' { 6 } else { 12 },
                ablate,
                ..spec(&body, 0)
            },
            nobinds(),
        )
    };
    agrees("C2 A", make(Ablate::default(), 'A'));
    agrees("C2 B", make(Ablate::default(), 'B'));
    needed(
        "C2",
        Ablate {
            prologue_bit: true,
            frame_counts: true,
            ..Ablate::default()
        },
        make,
    );
}

fn c3(v: char) -> World {
    let bodies = [
        Asm::new().call(0),
        Asm::new().call(1).call(1),
        Asm::new().const_(1).if_().end(),
    ];
    let reenter = if v == 'A' { 1 } else { 2 };
    run(
        &Spec {
            imports: 1,
            entry: 2,
            ..spec(&bodies, 2)
        },
        vec![host(move |w, inst, n| {
            if n == reenter {
                w.enter(inst, 3, NO_CALLER)?;
            }
            Ok(())
        })],
    )
}

#[test]
fn c3_host_reenters_on_the_first_or_second_call() {
    agrees("C3 call 1", c3('A'));
    agrees("C3 call 2", c3('B'));
}

fn c3b(ablate: Ablate, v: char) -> World {
    let bodies = [
        Asm::new().call(0).call(0),
        Asm::new().try_table(vec![Catch::Tag(0, 0)]).call(1).end(),
    ];
    let throws = if v == 'A' { 2 } else { 1 };
    run(
        &Spec {
            imports: 1,
            tags: 1,
            entry: 2,
            ablate,
            ..spec(&bodies, 2)
        },
        vec![host(move |_, _, n| {
            if n == throws {
                Err(Exc::Throw(0))
            } else {
                Ok(())
            }
        })],
    )
}

#[test]
fn c3b_host_throws_on_the_second_or_first_call() {
    agrees("C3b A", c3b(Ablate::default(), 'A'));
    agrees("C3b B", c3b(Ablate::default(), 'B'));
    needed(
        "C3b",
        Ablate {
            return_bit: true,
            ..Ablate::default()
        },
        c3b,
    );
}

#[test]
fn c4_tail_call_loop_interrupted() {
    let bodies = [
        Asm::new().return_call(1),
        Asm::new().return_call(0),
        Asm::new().call(0),
    ];
    let make = |ablate, v| {
        run(
            &Spec {
                fuel: if v == 'A' { 30 } else { 52 },
                ablate,
                ..spec(&bodies, 2)
            },
            nobinds(),
        )
    };
    agrees("C4 A", make(Ablate::default(), 'A'));
    agrees("C4 B", make(Ablate::default(), 'B'));
    needed(
        "C4",
        Ablate {
            prologue_bit: true,
            ..Ablate::default()
        },
        make,
    );
}

#[test]
fn c5_br_table_loop_interrupted() {
    // No target besides the default: the symbol is one bit wide only because
    // of the minimum, and that bit is all that counts the iterations.
    let bodies = [Asm::new().loop_().const_(0).br_table(&[], 0).end()];
    let make = |ablate, v| {
        run(
            &Spec {
                fuel: if v == 'A' { 40 } else { 70 },
                ablate,
                ..spec(&bodies, 0)
            },
            nobinds(),
        )
    };
    agrees("C5 A", make(Ablate::default(), 'A'));
    agrees("C5 B", make(Ablate::default(), 'B'));
    needed(
        "C5",
        Ablate {
            table_min_one_bit: true,
            ..Ablate::default()
        },
        make,
    );
    // Two targets besides the default: the width is two.
    let bodies = [Asm::new().loop_().const_(1).br_table(&[0, 0], 0).end()];
    agrees(
        "C5 wide",
        run(
            &Spec {
                fuel: 40,
                ..spec(&bodies, 0)
            },
            nobinds(),
        ),
    );
}

#[test]
fn c6_tail_call_from_a_host_entered_frame() {
    let bodies = [Asm::new().return_call(1), Asm::new().const_(1).if_().end()];
    agrees("C6", run(&spec(&bodies, 0), nobinds()));
}

#[test]
fn c7_host_throw_caught_by_try_table() {
    let bodies = [
        Asm::new().call(0),
        Asm::new()
            .try_table(vec![Catch::Tag(0, 0)])
            .call(1)
            .end()
            .const_(1)
            .if_()
            .end(),
    ];
    agrees(
        "C7",
        run(
            &Spec {
                imports: 1,
                tags: 1,
                entry: 2,
                ..spec(&bodies, 2)
            },
            vec![host(|_, _, _| Err(Exc::Throw(0)))],
        ),
    );
}

#[test]
fn c8_no_match_then_catch_all_then_uncaught() {
    let inner = Asm::new().try_table(vec![Catch::Tag(1, 0)]).throw(0).end();
    let outer = Asm::new()
        .try_table(vec![Catch::All(0)])
        .call(0)
        .end()
        .const_(1)
        .if_()
        .end();
    let bodies = [inner.clone(), outer];
    agrees(
        "C8 caught",
        run(
            &Spec {
                tags: 2,
                entry: 1,
                ..spec(&bodies, 1)
            },
            nobinds(),
        ),
    );
    agrees(
        "C8 uncaught",
        run(
            &Spec {
                tags: 2,
                entry: 0,
                ..spec(&bodies, 0)
            },
            nobinds(),
        ),
    );
}

fn c9(ablate: Ablate, v: char) -> World {
    // The same instruction passes once and then traps with no decision
    // between: 7 / (1 - mem[8]) after mem[8] became 1.
    let g = Asm::new()
        .const_(8)
        .load()
        .lset(0)
        .const_(8)
        .lget(0)
        .const_(1)
        .add()
        .store()
        .const_(7)
        .const_(1)
        .lget(0)
        .sub()
        .div_s()
        .drop_();
    let pre = if v == 'B' {
        Asm::new().const_(8).const_(1).store()
    } else {
        Asm::new()
    };
    let mut f = pre;
    f.ops.extend(Asm::new().call(0).call(0).ops);
    let bodies = [g, f];
    run(
        &Spec {
            ablate,
            entry: 1,
            ..spec(&bodies, 1)
        },
        nobinds(),
    )
}

#[test]
fn c9_pass_then_trap_at_one_site() {
    agrees("C9 A", c9(Ablate::default(), 'A'));
    agrees("C9 B", c9(Ablate::default(), 'B'));
    // Every call that returns now leaves a bit, so the pass-then-trap run
    // is told from the immediate trap by it as well as by the prologue bit:
    // both have to go for the two to leave the same words.
    needed(
        "C9",
        Ablate {
            prologue_bit: true,
            return_bit: true,
            ..Ablate::default()
        },
        c9,
    );
}
