//! JavaScript streams from hand-written bytecode, alone and mixed with Wasm in
//! one frame stack.
use super::{
    asm::{Asm, Catch},
    cases::{agrees, host},
    decode::decode,
    js_ref::{JI::*, JsFn, extra, func, i, wide},
    reference::{NO_CALLER, World},
};

fn top(w: &mut World, f: u32, arg: i64) {
    let _ = w.js_call(f, 2, NO_CALLER, arg);
}

/// `countdown(n)` calls `g(i)` for i = n down to 1.
pub fn countdown_world(n: i64, via: bool) -> World {
    let mut w = World::new();
    let call = if via { CallVia(1) } else { CallFn(1) };
    let fns = w.define_js(vec![
        func(vec![
            i(Smi(-1)),
            i(Star(2)),
            i(Ldar(0)),
            i(Star(1)),
            i(Label(0)),
            i(Ldar(1)),
            i(JumpIfFalse(1)),
            i(Ldar(1)),
            i(call),
            i(Ldar(1)),
            i(Add(2)),
            i(Star(1)),
            i(JumpLoop(0)),
            i(Label(1)),
            i(Ldar(1)),
            i(Return),
        ]),
        func(vec![
            i(Ldar(0)),
            i(Sub(0)),
            i(JumpIfFalse(0)),
            i(Inc),
            i(Label(0)),
            i(Ldar(0)),
            i(Return),
        ]),
    ]);
    top(&mut w, fns[0], n);
    w
}

#[test]
fn a_counting_loop_with_calls() {
    for n in [0, 1, 2, 5, 40] {
        agrees(&format!("countdown {n}"), countdown_world(n, false));
    }
    agrees("countdown through a builtin", countdown_world(3, true));
}

fn switch_body() -> JsFn {
    // f(x): switch on x over three cases, then a constant-pool jump, a Wide
    // jump and an ExtraWide conditional constant jump.
    func(vec![
        i(Ldar(0)),
        i(Switch(vec![1, 2, 3], 1)),
        i(Smi(100)),
        i(Jump(9)),
        i(Label(1)),
        i(Smi(11)),
        i(JumpConst(9)),
        i(Label(2)),
        i(Smi(22)),
        i(Jump(9)),
        i(Label(3)),
        wide(Smi(300)),
        wide(Jump(9)),
        i(Label(9)),
        i(Star(1)),
        extra(JumpIfTrueConst(8)),
        i(Smi(5)),
        i(Label(8)),
        wide(JumpIfFalseConst(7)),
        i(Inc),
        i(Label(7)),
        i(Ldar(1)),
        i(Return),
    ])
}

#[test]
fn switches_constant_jumps_and_scaled_bytecodes() {
    for x in [0, 1, 2, 3, 4, -1, 1000] {
        let mut w = World::new();
        let fns = w.define_js(vec![switch_body()]);
        top(&mut w, fns[0], x);
        agrees(&format!("switch {x}"), w);
    }
    // Several calls in one stream: the same function takes different arms.
    let mut w = World::new();
    let fns = w.define_js(vec![switch_body()]);
    for x in [3, 1, 2, 0, 3, 3] {
        top(&mut w, fns[0], x);
    }
    agrees("switch again and again", w);
}

pub fn throwing_world(catches: bool) -> World {
    // outer calls middle calls inner; inner throws when its argument is not 0.
    let mut w = World::new();
    let mut outer = func(vec![
        i(Label(0)),
        i(Ldar(0)),
        i(CallFn(1)),
        i(Label(1)),
        i(Smi(7)),
        i(Return),
        i(Label(2)),
        i(Smi(9)),
        i(Return),
    ]);
    if catches {
        outer.handlers.push((0, 1, 2));
    }
    let middle = func(vec![i(Ldar(0)), i(CallFn(2)), i(Inc), i(Return)]);
    let inner = func(vec![
        i(Ldar(0)),
        i(JumpIfFalse(0)),
        i(Throw),
        i(Label(0)),
        i(Return),
    ]);
    let fns = w.define_js(vec![outer, middle, inner]);
    for x in [0, 1, 0, 1] {
        top(&mut w, fns[0], x);
    }
    w
}

#[test]
fn exceptions_unwind_through_javascript_frames() {
    agrees("caught by the outer frame", throwing_world(true));
    agrees("uncaught", throwing_world(false));
}

#[test]
fn termination_is_not_catchable() {
    let mut w = World::new();
    let mut f = func(vec![
        i(Label(0)),
        i(Smi(1)),
        i(Label(3)),
        i(Inc),
        i(JumpLoop(3)),
        i(Label(1)),
        i(Return),
        i(Label(2)),
        i(Smi(2)),
        i(Return),
    ]);
    f.handlers.push((0, 1, 2));
    let fns = w.define_js(vec![f]);
    w.fuel = 200;
    top(&mut w, fns[0], 0);
    assert!(w.stopped);
    agrees("terminated", w);
}

/// `caller` calls a function of the page with nothing between them.
fn called_directly(call: super::js_ref::JI) -> World {
    let mut w = World::new();
    let fns = w.define_js(vec![
        func(vec![i(call), i(Inc), i(Return)]),
        func(vec![i(Smi(5)), i(Return)]),
    ]);
    top(&mut w, fns[0], 0);
    w
}

/// `f(...a, ...b)` calls `Reflect.apply`, which hands its frame to `f`: V8 made
/// no other frame, and says so.
#[test]
fn a_call_with_two_spreads_is_direct() {
    agrees("through Reflect.apply", called_directly(CallReflect(1)));
}

#[test]
fn a_direct_entry_comes_from_a_call() {
    let (words, _) = called_directly(CallRuntime(1)).finish();
    let got = decode(words);
    let error = got.status.expect_err("no function is called by one");
    assert!(
        error.message.contains("which is no call bytecode"),
        "{error:?}"
    );
}

#[test]
fn realms_are_named_before_entries() {
    let mut w = World::new();
    let mut other = func(vec![i(Smi(1)), i(Return)]);
    other.realm = 9;
    let caller = func(vec![i(CallFn(1)), i(CallFn(1)), i(Return)]);
    let fns = w.define_js(vec![caller, other]);
    top(&mut w, fns[0], 0);
    top(&mut w, fns[0], 0);
    agrees("two realms", w);
}

pub fn wasm_and_js(js_throws: bool, wasm_traps: bool) -> World {
    // JS f0 calls Wasm export 1, which calls the JS import f1 inside a try
    // and traps or not; f1 throws or not; JS catches in f0.
    let mut w = World::new();
    let mut f0 = func(vec![
        i(Label(0)),
        i(CallWasm(1, 1)),
        i(Label(1)),
        i(Smi(1)),
        i(Return),
        i(Label(2)),
        i(Smi(2)),
        i(Return),
    ]);
    f0.handlers.push((0, 1, 2));
    let f1 = func(if js_throws {
        vec![i(Throw)]
    } else {
        vec![i(Smi(5)), i(Return)]
    });
    let fns = w.define_js(vec![f0, f1]);
    let inner = Asm::new().call(0);
    let mut body = Asm::new()
        .try_table(vec![Catch::All(0)])
        .call(1)
        .end()
        .const_(0);
    body = if wasm_traps {
        body.const_(0).div_s().drop_()
    } else {
        body.drop_()
    };
    let m = w.module(1, &[inner, body], 0);
    let js = fns[1];
    let inst = w.instance(
        m,
        vec![host(move |w, _, _| {
            w.js_call(js, 3, NO_CALLER, 0).map(|_| ())
        })],
    );
    assert_eq!(inst, 1);
    top(&mut w, fns[0], 0);
    w
}

#[test]
fn javascript_and_wasm_share_one_stack() {
    for (throws, traps) in [(false, false), (true, false), (false, true), (true, true)] {
        agrees(
            &format!("mixed throws={throws} traps={traps}"),
            wasm_and_js(throws, traps),
        );
    }
}

#[test]
fn javascript_reached_from_wasm_through_the_host() {
    // Wasm calls a native host function that calls JavaScript (route 2), which
    // calls Wasm back.
    let mut w = World::new();
    let fns = w.define_js(vec![func(vec![i(CallWasm(1, 2)), i(Return)])]);
    let m = w.module(
        1,
        &[Asm::new().call(0), Asm::new().const_(1).if_().end()],
        0,
    );
    let js = fns[0];
    w.instance(
        m,
        vec![host(move |w, _, _| {
            w.js_call(js, 2, NO_CALLER, 0).map(|_| ())
        })],
    );
    let _ = w.call_export(1, 1);
    agrees("wasm to host to js to wasm", w);
}
