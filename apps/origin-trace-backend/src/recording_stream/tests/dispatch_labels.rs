//! A `switch` whose labels are worked out when it runs, as `case name('0x1'):`
//! in obfuscated code, and code that only looks like one. The bytecode has the
//! shape V8 writes: the labels one after the other, each compared with the
//! register that holds what the `switch` chooses on, then V8's own jump to
//! `default`, then the bodies. Statements and calls have a position.
use super::{
    dispatch_small::{LONG, built, choices},
    js_ref::{Ins, JI, JI::*, func, i},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::dispatch::Ranking;

/// The number of a turn, 6 to 1, is in register 0. The labels are 1, 2 and 3.
const TURNS: i64 = 6;
/// The function that gives back what it is called with. Functions 1, 2 and 3
/// say whether that is their number.
const NAME: u32 = 0;

fn all(ops: impl IntoIterator<Item = JI>) -> Vec<Ins> {
    ops.into_iter().map(i).collect()
}

/// Runs `while (--n) { store; body; read register 3; }`, where `body` ends at label 9.
fn stream(body: Vec<Ins>) -> Vec<u64> {
    let mut functions = vec![func(vec![i(Return)])];
    for number in 1..=3 {
        let is = [Star(1), Smi(number), Same(1), Return];
        functions.push(func(all(is)));
    }
    let mut code = all([Smi(-1), Star(2), Label(0), Statement(20)]);
    code.extend(all([Ldar(0), Add(2), Star(0), JumpIfFalse(19), Store]));
    code.extend(body);
    code.extend(all([Label(9), Statement(900), Ldar(3), Store]));
    code.extend(all([Expression(10), JumpLoop(0)]));
    code.extend(all([Label(19), Statement(990), Return]));
    functions.push(func(code));
    let mut w = World::new();
    let main = *w.define_js(functions).last().unwrap();
    w.js_call(main, 2, NO_CALLER, TURNS + 1).unwrap();
    w.finish().0
}

/// The ranking of such a loop and, per place in it, the text each turn went to.
fn ranked(body: Vec<Ins>) -> (Ranking, Vec<Vec<Option<u32>>>) {
    let (_disk, reader) = built(stream(body));
    let ranking = reader.dispatchers(20, LONG).unwrap();
    let orders = ranking.dispatchers.iter().map(|d| {
        let place = |name: &Option<String>| {
            let handler = d
                .handlers
                .iter()
                .find(|h| Some(&h.handler) == name.as_ref());
            handler.unwrap().source_position
        };
        choices(&reader, d).iter().map(place).collect()
    });
    let orders = orders.collect();
    (ranking, orders)
}

/// The text each turn went to when all of `body` is one choice.
fn order(body: Vec<Ins>) -> [u32; TURNS as usize] {
    let (ranking, orders) = ranked(body);
    assert!(ranking.complete && ranking.apart.is_empty(), "{ranking:#?}");
    assert_eq!(orders.len(), 1, "{orders:?} {ranking:#?}");
    assert_eq!(ranking.dispatchers[0].executions, TURNS as u64);
    let order: Vec<u32> = orders[0].iter().map(|at| at.unwrap()).collect();
    order.try_into().unwrap()
}

/// What turns 6 to 1 go to.
const RIGHT: [u32; TURNS as usize] = [400, 400, 400, 300, 200, 100];

/// `case <label>:` after the code that leaves the label in the accumulator.
fn case(number: usize, label: impl IntoIterator<Item = JI>) -> Vec<Ins> {
    all(label.into_iter().chain([Same(1), JumpIfTrue(number)]))
}

/// `case number:`
fn plain(number: usize) -> Vec<Ins> {
    case(number, [Smi(number as i64)])
}

/// `case name(number):`
fn called(number: usize) -> Vec<Ins> {
    let at = Expression(60 + number as u32);
    case(number, [Smi(number as i64), at, CallFn(NAME)])
}

/// `store; break;`, at 100 times its number.
fn body(number: usize) -> [JI; 5] {
    let at = 100 * number as u32;
    [Statement(at), Smi(1), Store, Statement(at + 5), Jump(9)]
}

/// V8's own jump, and the bodies in the order of `labels`, where 4 is
/// `default`.
fn bodies(labels: &[usize]) -> Vec<Ins> {
    let mut code = all([Jump(4)]);
    for label in labels {
        code.extend(all([Label(*label)].into_iter().chain(body(*label))));
    }
    code
}

/// `if (n === number) {...} else`: `label` leaves the number, and the body stands
/// behind the test.
fn arm(number: usize, label: Vec<JI>) -> Vec<JI> {
    let test = [Same(0), JumpIfFalse(10 + number)];
    let arm = [label, test.into(), body(number).into()].concat();
    arm.into_iter().chain([Label(10 + number)]).collect()
}

/// `if (n === 1) {...} else if (n === 2) {...} else if (n === 3) {...} else {...}`
fn ladder(label: impl Fn(usize) -> Vec<JI>) -> Vec<Ins> {
    let if_ = |n: usize| {
        [Statement(50 + n as u32)]
            .into_iter()
            .chain(arm(n, label(n)))
    };
    all((1..=3).flat_map(if_).chain(body(4)))
}

/// `switch (n) {...}`
fn switch(labels: [Vec<Ins>; 3], order: &[usize]) -> Vec<Ins> {
    let mut code = all([Statement(50), Ldar(0), Star(1)]);
    code.extend(labels.into_iter().flatten());
    code.extend(bodies(order));
    code
}

#[test]
fn labels_that_call_are_one_choice_wherever_they_stand() {
    for calls in 1..8usize {
        let labels = [1, 2, 3].map(|n: usize| match calls >> (n - 1) & 1 {
            0 => plain(n),
            _ => called(n),
        });
        for places in [[4, 1, 2, 3], [1, 2, 4, 3], [1, 2, 3, 4]] {
            let got = order(switch(labels.clone(), &places));
            assert_eq!(got, RIGHT, "calls {calls:03b}, bodies {places:?}");
        }
    }
}

#[test]
fn a_label_may_branch_go_round_and_write_what_is_read_later() {
    // `case name(3) ? name(n) : 0:`
    let branches = |n: usize| {
        let (other, met) = (10 + n, 13 + n);
        let label = [
            vec![Smi(3), Expression(60), CallFn(NAME), JumpIfFalse(other)],
            vec![Smi(n as i64), CallFn(NAME), Jump(met)],
            vec![Label(other), Smi(0), Label(met)],
        ];
        case(n, label.concat())
    };
    // `case [...]:`, which V8 fills in a loop: register 3 goes from n to 0.
    let loops = |n: usize| {
        let (again, out) = (10 + n, 13 + n);
        let label = [
            vec![Smi(n as i64), Star(3), Label(again), Ldar(3)],
            vec![JumpIfFalse(out), Ldar(3), Add(2), CallFn(NAME), Star(3)],
            vec![JumpLoop(again), Label(out), Smi(n as i64)],
        ];
        case(n, label.concat())
    };
    // `case (kept = n):`
    let writes = |n: usize| case(n, [Smi(n as i64), Star(3)]);
    let shapes = [
        ("branches", [1, 2, 3].map(branches)),
        ("loops", [1, 2, 3].map(loops)),
        ("writes", [1, 2, 3].map(writes)),
    ];
    for (name, labels) in shapes {
        assert_eq!(order(switch(labels, &[1, 2, 3, 4])), RIGHT, "{name}");
    }
}

/// `case (kept = name(number), number):`, whose comma begins a statement.
fn comma(number: usize) -> Vec<Ins> {
    let call = [Smi(number as i64), Expression(60), CallFn(NAME), Star(3)];
    let right = [Statement(70 + number as u32), Smi(number as i64)];
    case(number, call.into_iter().chain(right))
}

#[test]
fn a_statement_may_begin_in_a_label() {
    for commas in 1..8usize {
        let labels = [1, 2, 3].map(|n: usize| match commas >> (n - 1) & 1 {
            0 => called(n),
            _ => comma(n),
        });
        for places in [[4, 1, 2, 3], [1, 2, 4, 3], [1, 2, 3, 4]] {
            let got = order(switch(labels.clone(), &places));
            assert_eq!(got, RIGHT, "commas {commas:03b}, bodies {places:?}");
        }
    }
    // V8 compares the first with the variable, and copies that for the others.
    let mut code = all([Statement(50), Smi(1), Statement(70)]);
    code.extend(all([Same(0), Mov(0, 1), JumpIfTrue(1)]));
    code.extend([2, 3].into_iter().flat_map(comma));
    code.extend(bodies(&[1, 2, 3, 4]));
    assert_eq!(order(code), RIGHT);
}

/// `if (n === name(1)) {...} else if ...` in a function inside the one that has
/// `n`, so that each `if` reads it again.
#[test]
fn a_ladder_may_read_its_value_again_when_nothing_assigns_it() {
    let again = |read: JI, n: usize| {
        let call = [Smi(n as i64), Expression(60), CallFn(NAME)];
        let test = [read, Star(1)].into_iter().chain(call);
        let test = test.chain([Same(1), JumpIfFalse(10 + n)]);
        let code = [Statement(50 + n as u32)].into_iter().chain(test);
        code.chain(body(n)).chain([Label(10 + n)])
    };
    let ladder = |read: JI| {
        let ifs = (1..=3).flat_map(|n| again(read.clone(), n));
        all(ifs.chain(body(4)))
    };
    assert_eq!(order(ladder(Constant(0))), RIGHT);
    // `name` could have assigned this one.
    let (ranking, _) = ranked(ladder(Variable(0)));
    assert!(ranking.dispatchers.is_empty(), "{ranking:#?}");
}

#[test]
fn a_ladder_of_ifs_may_call_in_its_conditions() {
    let calls = |n: usize| vec![Smi(n as i64), Expression(60), CallFn(NAME)];
    assert_eq!(order(ladder(calls)), RIGHT);
    // `else { name(0); if (...) ... }`: a statement of the program.
    let own = |n: usize| {
        [
            Statement(40),
            Smi(0),
            CallFn(NAME),
            Statement(50 + n as u32),
        ]
    };
    let states = |n: usize| [own(n).into(), calls(n)].concat();
    let (ranking, _) = ranked(ladder(states));
    assert!(ranking.dispatchers.is_empty(), "{ranking:#?}");
    assert!(ranking.complete, "{ranking:#?}");
}

/// `if (n !== 1) { if (name(0)) break; if (n !== 2) {...} }`: V8 jumps forward
/// when they are equal here too, and what stands between is no label.
#[test]
fn an_if_inside_an_if_is_no_label() {
    let unequal = |n: usize, to| [Statement(50), Smi(n as i64), Same(0), JumpIfTrue(to)];
    let calls = [Statement(40), Smi(0), CallFn(NAME), JumpIfTrue(9)];
    // `nested(at)` jumps to `at(n)` when n is the number.
    let nested = |at: fn(usize) -> usize| {
        let inner = [2, 3].map(|n| [calls.clone().to_vec(), unequal(n, at(n)).into()]);
        all([unequal(1, at(1)).into(), inner.concat().concat()].concat())
    };
    // With an `else` each, whose bodies stand in reverse.
    let mut code = nested(|n| n);
    code.extend(bodies(&[4, 3, 2, 1]));
    let mut codes = vec![code];
    // Without: all go to the end, where V8 may have a jump without a place. The
    // last holds something, a jump of the program or nothing.
    for held in [body(4).to_vec(), vec![Statement(45), Jump(9)], Vec::new()] {
        let mut code = nested(|_| 8);
        code.extend(all(held.into_iter().chain([Label(8), Jump(9)])));
        codes.push(code);
    }
    for (number, code) in codes.into_iter().enumerate() {
        let (ranking, _) = ranked(code);
        assert!(ranking.dispatchers.is_empty(), "{number} {ranking:#?}");
        assert!(ranking.complete, "{number} {ranking:#?}");
    }
}

#[test]
fn labels_behind_a_jump_table_belong_to_it() {
    // V8 asks whether the value is an integer first. A number between those of
    // the table goes on behind it.
    let (whole, holed) = (vec![1, 2], vec![1, 7, 3]);
    for (table, label) in [(&whole, called(3)), (&whole, comma(3)), (&holed, comma(2))] {
        let mut code = all([Statement(50), Ldar(0), Star(3), Same(0), JumpIfFalse(7)]);
        code.extend(all([
            Ldar(3),
            Switch(table.clone(), 1),
            Label(7),
            Mov(0, 1),
        ]));
        code.extend(label);
        code.extend(bodies(&[1, 2, 3, 4]));
        assert_eq!(order(code), RIGHT);
    }
}

#[test]
fn a_switch_on_a_constant_is_one_choice() {
    // `switch (true) { case is1(n): ...`
    let label = |n: usize| case(n, [Ldar(0), Expression(60), CallFn(n as u32)]);
    // `case n === 2 && n === 2:`, whose tests are about `n`, as no test before
    // them is.
    let same = [Smi(2), Same(0)];
    let both = [
        same.clone(),
        [JumpIfFalse(12), Smi(2)],
        [Same(0), Label(12)],
    ];
    for second in [label(2), case(2, both.concat())] {
        let mut code = all([Statement(50), Smi(1), Star(1)]);
        code.extend([label(1), second, label(3)].concat());
        code.extend(bodies(&[1, 2, 3, 4]));
        assert_eq!(order(code), RIGHT);
    }
}

/// `ends && (c = 0); switch (c) {...}`: which of two values the `switch` gets is
/// not in the code before it.
#[test]
fn a_switch_on_what_a_branch_may_have_written_keeps_its_first_case() {
    let mut code = all([Statement(30), Ldar(0), Star(1), Ldar(0), JumpIfTrue(17)]);
    code.extend(all([Smi(0), Star(1), Label(17), Statement(50)]));
    code.extend([1, 2, 3].into_iter().flat_map(plain));
    code.extend(bodies(&[1, 2, 3, 4]));
    assert_eq!(order(code), RIGHT);
}

#[test]
fn a_handler_that_tests_the_value_again_stays_whole() {
    // `n === 1 ? (name(), n === 3 ? ... : ...) : n === 2 ? ... : ...`
    let again = [
        Expression(100),
        CallFn(NAME),
        Smi(3),
        Same(0),
        JumpIfFalse(15),
    ];
    let both = [Store, Jump(9), Label(15), Store, Jump(9), Label(16)];
    let first = [Statement(50), Smi(1), Same(0), JumpIfFalse(16)];
    let mut code = all(first.into_iter().chain(again).chain(both));
    code.extend(all([2, 3]
        .iter()
        .flat_map(|n| arm(*n, vec![Smi(*n as i64)]))));
    code.extend(all(body(4)));
    assert_eq!(order(code), RIGHT);
    // `case 1: switch (n + name(0)) {...}` on another value, and on `n - 1`,
    // which V8 keeps for the labels.
    for tag in [vec![Smi(0), CallFn(NAME), Add(0)], vec![Ldar(0), Add(2)]] {
        let mut code = switch([1, 2, 3].map(called), &[2, 3, 4]);
        code.extend(all([Label(1), Statement(100)]));
        code.extend(all(tag.into_iter().chain([Star(3)])));
        for label in [5, 0, 7] {
            code.extend(all([Smi(label), Same(3), JumpIfTrue(9)]));
        }
        code.extend(all([Statement(110), Jump(9)]));
        let (ranking, orders) = ranked(code);
        assert!(ranking.complete, "{ranking:#?}");
        assert_eq!(orders[0], RIGHT.map(Some), "{ranking:#?}");
    }
}

/// A `switch` whose label of 2 has a way out that is no case, as `case yield:`
/// has to the `finally` around it.
fn unfollowed() -> Vec<Ins> {
    let label = [Smi(0), Expression(60), CallFn(NAME), JumpIfTrue(9), Smi(2)];
    switch([called(1), case(2, label), called(3)], &[1, 2, 3, 4])
}

/// The stream of that `switch`, for the tests of the answers.
pub fn in_parts() -> Vec<u64> {
    stream(unfollowed())
}

#[test]
fn a_switch_that_cannot_be_followed_is_never_called_complete() {
    let (ranking, orders) = ranked(unfollowed());
    assert!(!ranking.complete);
    // Three ways, of the turns that `case 1` did not take.
    assert_eq!(orders, [[400, 400, 400, 300, 200].map(Some)]);
    let [(function, parts)] = &ranking.apart[..] else {
        panic!("{ranking:#?}");
    };
    assert_eq!((function.kind, function.id, parts.len()), ("js", 4, 2));
    assert!(
        parts.contains(&ranking.dispatchers[0].offset) && ranking.dispatchers[0].apart,
        "{ranking:#?}"
    );
}
