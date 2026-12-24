//! Which text of the source each handler of a `switch` is given, over the
//! shapes V8 writes: the jump of its own that every value no case takes goes
//! through, the tests before a jump table, and code no position stands for.
use super::{
    dispatch_small::{LONG, built, choices},
    js_ref::{Ins, JI, JI::*, func, i},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::{dispatch::Dispatcher, js_place::NO_POSITION};

/// The number of a turn, 6 to 1, is in register 0. Turns of 1, 2 and 3 have a
/// case, whose body stands at 100 times the number; the others have none.
const TURNS: i64 = 6;
/// Where the text of `default`, of the statement after the switch and of the
/// loop around it stands.
const DEFAULT: u32 = 900;
const AFTER: u32 = 950;
const LOOP: u32 = 10;

fn all(ops: impl IntoIterator<Item = JI>) -> Vec<Ins> {
    ops.into_iter().map(i).collect()
}

/// `while (--n) { store; switch (n) {...} after; }`, with the switch in `body`
/// and what comes after it at label 9.
fn turns(body: Vec<Ins>, after: Vec<Ins>) -> Dispatcher {
    let mut code = all([Smi(-1), Star(2), Label(0), Statement(20)]);
    code.extend(all([Ldar(0), Add(2), Star(0), JumpIfFalse(10), Store]));
    code.extend(body);
    code.push(i(Label(9)));
    code.extend(after);
    code.extend(all([Expression(LOOP), JumpLoop(0), Label(10), Return]));
    let mut w = World::new();
    let f = w.define_js(vec![func(code)])[0];
    w.js_call(f, 2, NO_CALLER, TURNS + 1).unwrap();
    let (_disk, reader) = built(w.finish().0);
    let mut found = reader.dispatchers(5, LONG).unwrap().dispatchers;
    assert_eq!(found.len(), 1, "{found:#?}");
    let best = found.remove(0);
    choices(&reader, &best);
    best
}

/// A statement of its own.
fn statement() -> Vec<Ins> {
    all([Statement(AFTER), Smi(1), Star(1)])
}

/// Tests of register 0 against 1, 2 and 3, each a jump to the label of its
/// number, and then V8's own jump.
fn compared(otherwise: usize) -> Vec<Ins> {
    let mut code = all([Statement(50)]);
    for number in 1..=3 {
        code.push(i(Ldar(0)));
        code.extend((0..number).map(|_| i(Add(2))));
        code.push(i(JumpIfFalse(number)));
    }
    code.push(i(Jump(otherwise)));
    code
}

/// What V8 writes for cases close to each other: 6 stands for a value that is
/// no small integer, which a test of V8's own sends past the table.
fn table(otherwise: usize) -> Vec<Ins> {
    let mut code = all([Statement(50), Ldar(0)]);
    code.extend((0..6).map(|_| i(Add(2))));
    code.extend(all([
        JumpIfFalse(7),
        Ldar(0),
        Star(3),
        Same(0),
        JumpIfFalse(7),
        Ldar(3),
        Switch(vec![1, 2, 3], 1),
        Label(7),
        Ldar(0),
        Jump(otherwise),
    ]));
    code
}

/// Bodies in the order of `labels`, where 4 is `default`.
fn bodies(labels: &[usize]) -> Vec<Ins> {
    let body = |label: usize| {
        let at = if label == 4 {
            DEFAULT
        } else {
            100 * label as u32
        };
        let code = [Statement(at), Smi(1), Star(3), Statement(at + 5), Jump(9)];
        all([Label(label)].into_iter().chain(code))
    };
    labels.iter().flat_map(|label| body(*label)).collect()
}

/// How often each handler was chosen, and where its text stands.
fn positions(d: &Dispatcher) -> Vec<(u64, Option<u32>)> {
    let mut found: Vec<_> = d
        .handlers
        .iter()
        .map(|h| {
            let why = h.source_position.is_none().then_some(NO_POSITION);
            assert_eq!(h.source_unavailable, why, "{h:?}");
            (h.count, h.source_position)
        })
        .collect();
    found.sort_unstable();
    found
}

#[test]
fn a_step_no_case_takes_has_the_text_of_the_default_wherever_it_stands() {
    for tests in [compared, table] {
        for order in [[4, 1, 2, 3], [1, 4, 2, 3], [1, 2, 4, 3], [1, 2, 3, 4]] {
            let mut code = tests(4);
            code.extend(bodies(&order));
            let (one, two, three) = ((1, Some(100)), (1, Some(200)), (1, Some(300)));
            assert_eq!(
                positions(&turns(code, statement())),
                [one, two, three, (3, Some(DEFAULT))],
                "the bodies stand as {order:?}"
            );
        }
    }
}

#[test]
fn a_step_no_case_takes_goes_on_after_a_switch_without_a_default() {
    for tests in [compared, table] {
        // With a statement there, or with the end of the loop.
        for (after, at) in [(statement(), AFTER), (Vec::new(), LOOP)] {
            let mut code = tests(9);
            code.extend(bodies(&[1, 2, 3]));
            let got = positions(&turns(code, after));
            assert!(got.contains(&(3, Some(at))), "{got:?}");
        }
    }
}

#[test]
fn the_tests_v8_writes_before_a_table_are_part_of_the_choice() {
    let mut code = table(4);
    code.extend(bodies(&[1, 2, 3, 4]));
    let best = turns(code, statement());
    // The step whose value is no small integer never reaches the table.
    assert_eq!(best.executions, TURNS as u64);
    assert_eq!(best.source_position, Some(50));
    assert!(best.handler_keys.starts_with("recorded"), "{best:#?}");
    let mut selected: Vec<_> = best
        .handlers
        .iter()
        .map(|h| {
            let by = h.selected_by.clone().unwrap();
            assert_eq!(by.kind, "switch_case");
            (by.values, by.default)
        })
        .collect();
    selected.sort_unstable();
    assert_eq!(
        selected,
        [
            (vec![], true),
            (vec![1], false),
            (vec![2], false),
            (vec![3], false)
        ]
    );
}

/// `x = n === 1 ? a : n === 2 ? 22 : ...`: nothing the bytecode says tells one
/// arm from another, and what comes next is no arm's.
#[test]
fn a_place_without_a_position_of_its_own_has_none() {
    for then in [Statement(700), Expression(700)] {
        let mut code = compared(4);
        for (label, value) in [(1, Ldar(1)), (2, Smi(22)), (3, Ldar(3)), (4, Smi(44))] {
            code.extend(all([Label(label), value, Jump(8)]));
        }
        // Where the arms meet, the value they left is used.
        code.extend(all([Label(8), then.clone(), Add(2), Star(3)]));
        let got = turns(code, statement());
        let arms = [(1, None), (1, None), (1, None), (3, None)];
        assert_eq!(positions(&got), arms, "{then:?}: {got:#?}");
    }
}
