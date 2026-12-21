//! Dispatchers of small programs this repository writes itself, so that the
//! form of each answer is checked where no recording of V8 is at hand.
//! [`super::dispatch`] checks the same reading against V8's recordings.
use super::{
    asm::Asm,
    files::Disk,
    js_ref::{Ins, JI::*, func, i},
    reader::whole,
    reference::{NO_CALLER, World},
};
use crate::recording_stream::{
    dispatch::{Dispatcher, Sequence},
    reader::StreamReader,
    walk::FuncKey,
};
use std::time::Duration;

fn built(words: Vec<u64>) -> (Disk, StreamReader) {
    let (disk, reader) = whole(words);
    reader.build(None).unwrap();
    (disk, reader)
}

fn read(
    reader: &StreamReader,
    d: &Dispatcher,
    after: Option<u64>,
    limit: usize,
    budget: Duration,
) -> Sequence {
    let key = FuncKey {
        wasm: d.function.kind == "wasm",
        id: d.function.id,
        func: d.function.function,
    };
    reader
        .dispatch_sequence(key, d.offset, after, limit, budget)
        .unwrap()
}

/// Reads the best candidate's choices whole, in pages of two and with no time
/// to walk, which must all agree, and returns the handlers' identifiers.
fn choices(reader: &StreamReader, d: &Dispatcher) -> Vec<Option<String>> {
    let long = Duration::from_secs(60);
    let all = read(reader, d, None, 1000, long);
    assert!(all.exhausted && all.index_complete);
    for (limit, budget) in [(2, long), (1000, Duration::ZERO)] {
        let (mut after, mut steps) = (None, Vec::new());
        loop {
            let page = read(reader, d, after, limit, budget);
            steps.extend(page.choices.iter().map(|c| c.step));
            if page.exhausted {
                break;
            }
            assert!(page.next_after_step > after, "{page:?}");
            after = page.next_after_step;
        }
        let whole: Vec<u64> = all.choices.iter().map(|c| c.step).collect();
        assert_eq!(steps, whole, "pages of {limit} within {budget:?}");
    }
    assert_eq!(d.executions as usize, all.choices.len());
    all.choices.into_iter().map(|c| c.handler).collect()
}

/// A loop that counts register 0 down from `n`, with `body` once per turn. The
/// body ends at label 9 and register 2 holds -1.
fn countdown(body: Vec<Ins>, n: i64) -> World {
    let mut code = vec![i(Smi(-1)), i(Star(2)), i(Label(0))];
    code.extend(body);
    code.extend([
        i(Label(9)),
        i(Ldar(0)),
        i(Add(2)),
        i(Star(0)),
        i(JumpIfTrue(10)),
        i(Return),
        i(Label(10)),
        i(JumpLoop(0)),
    ]);
    let mut w = World::new();
    let f = w.define_js(vec![func(code)])[0];
    w.js_call(f, 2, NO_CALLER, n).unwrap();
    w
}

/// The choices as small numbers, by the first time each handler shows.
fn pattern(choices: &[Option<String>]) -> Vec<usize> {
    let mut seen: Vec<&Option<String>> = Vec::new();
    choices
        .iter()
        .map(|c| {
            seen.iter().position(|s| *s == c).unwrap_or_else(|| {
                seen.push(c);
                seen.len() - 1
            })
        })
        .collect()
}

fn cases(mut body: Vec<Ins>) -> Vec<Ins> {
    for (label, value) in [(1, 11), (2, 22), (3, 33), (4, 44)] {
        body.extend([i(Label(label)), i(Smi(value)), i(Star(3)), i(Jump(9))]);
    }
    body
}

fn switch() -> Vec<Ins> {
    cases(vec![i(Ldar(0)), i(Switch(vec![1, 2, 3], 1)), i(Jump(4))])
}

/// A stream of a switch that chose 6 times: none of its cases three times,
/// then one case each.
pub fn switched() -> Vec<u64> {
    countdown(switch(), 6).finish().0
}

#[test]
fn a_switch_and_a_ladder_of_tests_are_one_choice_each() {
    // Zero is told from 1, 2 and 3 by three tests of register 0.
    let ladder = cases(vec![
        i(Smi(-1)),
        i(Star(2)),
        i(Ldar(0)),
        i(Add(2)),
        i(JumpIfFalse(1)),
        i(Ldar(0)),
        i(Add(2)),
        i(Add(2)),
        i(JumpIfFalse(2)),
        i(Ldar(0)),
        i(Add(2)),
        i(Add(2)),
        i(Add(2)),
        i(JumpIfFalse(3)),
        i(Jump(4)),
    ]);
    for (name, body) in [("switch", switch()), ("ladder", ladder)] {
        let (_disk, reader) = built(countdown(body, 6).finish().0);
        let found = reader.dispatchers(5).unwrap();
        let best = &found[0];
        assert_eq!(best.form, "branch", "{name}: {found:#?}");
        assert_eq!(best.handler_count, 4, "{name}: {found:#?}");
        let choices = choices(&reader, best);
        // 6, 5 and 4 have no case; 3, 2 and 1 have one each.
        assert_eq!(pattern(&choices), [0, 0, 0, 1, 2, 3], "{name}: {choices:?}");
        assert!(best.handlers.iter().all(|h| h.offset.is_some()));
        assert_eq!(best.handlers[0].count, 3);
    }
}

#[test]
fn a_wasm_table_of_functions_and_a_branch_table_name_their_handlers() {
    let handler = || Asm::new().const_(1).drop_();
    let down = |x: Asm| x.lget(0).const_(1).sub().lset(0).lget(0).br_if(0).end();
    let start = || Asm::new().const_(3).lset(0).loop_();
    let indirect = [
        handler(),
        handler(),
        handler(),
        handler(),
        down(start().lget(0).call_indirect()),
    ];
    let table = [down(
        start()
            .block()
            .block()
            .block()
            .lget(0)
            .br_table(&[0, 0, 1, 2], 0)
            .end()
            .nop()
            .end()
            .nop()
            .end(),
    )];
    for (bodies, entry, form) in [(&indirect[..], 4, "call"), (&table[..], 0, "branch")] {
        let mut w = World::new();
        let m = w.module(0, bodies, 0);
        let inst = w.instance(m, Vec::new());
        for _ in 0..2 {
            w.call_export(inst, entry).unwrap();
        }
        let (_disk, reader) = built(w.finish().0);
        let found = reader.dispatchers(5).unwrap();
        let best = &found[0];
        assert_eq!(best.form, form);
        let choices = choices(&reader, best);
        assert_eq!(pattern(&choices), [0, 1, 2, 0, 1, 2], "{form}: {choices:?}");
        if form == "call" {
            let names: Vec<&str> = choices.iter().map(|c| c.as_deref().unwrap()).collect();
            assert_eq!(names[..3], ["wasm:1:3", "wasm:1:2", "wasm:1:1"]);
            assert!(best.handlers.iter().all(|h| h.function.is_some()));
        }
    }
}

#[test]
fn a_place_that_chooses_nothing_is_not_found() {
    let (_disk, reader) = built(countdown(vec![i(Smi(1))], 4).finish().0);
    assert!(reader.dispatchers(5).unwrap().is_empty());
    let key = FuncKey {
        wasm: false,
        id: 0,
        func: 0,
    };
    let error = reader
        .dispatch_sequence(key, 0, None, 10, Duration::from_secs(1))
        .unwrap_err();
    assert!(error.to_string().contains("no place"), "{error}");
}
