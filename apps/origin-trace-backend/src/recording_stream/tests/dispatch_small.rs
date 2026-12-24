//! Dispatchers of small programs this repository writes itself, so that the
//! form of each answer is checked where no recording of V8 is at hand.
//! [`super::dispatch`] checks the same reading against V8's recordings.
use super::{
    asm::Asm,
    dispatch_reads::stands,
    files::Disk,
    js_ref::{Ins, JI::*, func, i},
    reader::{all_steps, whole},
    reference::{Bind, NO_CALLER, World},
};
use crate::recording_stream::{
    dispatch::{Dispatcher, From, PageCursor, Sequence},
    reader::StreamReader,
    steps::Detail,
    walk::FuncKey,
};
use std::time::Duration;

pub const LONG: Duration = Duration::from_secs(60);

pub fn built(words: Vec<u64>) -> (Disk, StreamReader) {
    let (disk, reader) = whole(words);
    reader.build(None).unwrap();
    (disk, reader)
}

pub fn key_of(d: &Dispatcher) -> FuncKey {
    FuncKey {
        wasm: d.function.kind == "wasm",
        id: d.function.id,
        func: d.function.function.unwrap_or(0),
    }
}

pub fn read(
    reader: &StreamReader,
    d: &Dispatcher,
    from: From,
    limit: usize,
    budget: Duration,
) -> Sequence {
    reader
        .dispatch_sequence(key_of(d), d.offset, from, limit, budget)
        .unwrap()
}

/// Reads the best candidate's choices whole, in pages of two and with no time
/// to walk, which must all agree, and returns the handlers' identifiers.
pub fn choices(reader: &StreamReader, d: &Dispatcher) -> Vec<Option<String>> {
    let all = read(reader, d, From::Start, 1000, LONG);
    assert!(all.exhausted && all.index_complete);
    for (limit, budget) in [(2, LONG), (1000, Duration::ZERO)] {
        let (mut from, mut steps) = (From::Start, Vec::new());
        loop {
            let page = read(reader, d, from, limit, budget);
            // A page says whether its limit or its time ended it.
            assert_eq!(
                page.budget_exhausted,
                !page.exhausted && page.choices.len() < limit,
                "{page:?}"
            );
            steps.extend(page.choices.iter().map(|c| c.step));
            let Some(next) = &page.next_cursor else {
                break;
            };
            let next = PageCursor::parse(next).unwrap();
            if let From::Page(last) = from {
                assert_ne!(last, next, "{page:?}");
            }
            from = From::Page(next);
        }
        let whole: Vec<u64> = all.choices.iter().map(|c| c.step).collect();
        assert_eq!(steps, whole, "pages of {limit} within {budget:?}");
    }
    assert_eq!(d.executions as usize, all.choices.len());
    let steps = all_steps(reader, Detail::Instruction, 100);
    stands(&steps, d, &all.choices, false);
    all.choices.into_iter().map(|c| c.handler).collect()
}

/// A loop that counts register 0 down from `n`, with `body` once per turn. The
/// body ends at label 9 and register 2 holds -1.
pub fn countdown(body: Vec<Ins>, n: i64) -> World {
    countdown_in(World::new(), body, n)
}

fn countdown_in(mut w: World, body: Vec<Ins>, n: i64) -> World {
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

pub fn switch() -> Vec<Ins> {
    cases(vec![i(Ldar(0)), i(Switch(vec![1, 2, 3], 1)), i(Jump(4))])
}

/// A stream of one JavaScript call that entered three Wasm functions.
pub fn wasm_from_one_call() -> Vec<u64> {
    let mut w = World::new();
    let handler = || Asm::new().const_(1).drop_();
    let m = w.module(0, &[handler(), handler(), handler(), handler()], 0);
    let inst = w.instance(m, Vec::new());
    let body = vec![i(Ldar(0)), i(CallWasmAcc(inst))];
    countdown_in(w, body, 3).finish().0
}

/// A stream of a switch that chose 6 times: none of its cases three times,
/// then one case each.
pub fn switched() -> Vec<u64> {
    countdown(switch(), 6).finish().0
}

/// The cookbook test of `reb-api mcp` runs recipe 36 over this stream. Write
/// the bytes there again when this changes.
#[test]
fn the_stream_of_the_cookbook_is_the_one_written_here() {
    let bytes: Vec<u8> = switched()
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let kept = include_bytes!("../../../tests/mcp_stdio/cookbook/js-switch.words");
    assert!(bytes == kept, "write the {} bytes again", bytes.len());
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
        let found = reader.dispatchers(5, LONG).unwrap().dispatchers;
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
        let found = reader.dispatchers(5, LONG).unwrap().dispatchers;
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
    assert!(reader.dispatchers(5, LONG).unwrap().dispatchers.is_empty());
    let key = FuncKey {
        wasm: false,
        id: 0,
        func: 0,
    };
    let error = reader
        .dispatch_sequence(key, 0, From::Start, 10, Duration::from_secs(1))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no offset of that function does"),
        "{error}"
    );
}

#[test]
fn a_switch_whose_cases_only_write_registers_keeps_its_cases() {
    // `case 1: a = a + b; break;` and then a test of the number once more.
    let mut body = vec![i(Ldar(0)), i(Switch(vec![1, 2, 3], 1)), i(Jump(4))];
    for label in [1, 2, 3, 4] {
        body.extend([
            i(Label(label)),
            i(Ldar(3)),
            i(Add(2)),
            i(Star(3)),
            i(Jump(8)),
        ]);
    }
    body.extend([i(Label(8)), i(Ldar(0)), i(JumpIfFalse(9))]);
    let (_disk, reader) = built(countdown(body, 6).finish().0);
    let found = reader.dispatchers(5, LONG).unwrap().dispatchers;
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!((found[0].form, found[0].handler_count), ("branch", 4));
    let choices = choices(&reader, &found[0]);
    assert_eq!(pattern(&choices), [0, 0, 0, 1, 2, 3], "{choices:?}");
}

#[test]
fn tests_with_a_store_or_a_call_between_them_are_choices_of_their_own() {
    // Four ways in all, and two at each test.
    let ladder = |between: Vec<Ins>| {
        let mut body = vec![i(Ldar(0)), i(Add(2)), i(JumpIfFalse(1))];
        body.extend(between.clone());
        body.extend([i(Ldar(0)), i(Add(2)), i(Add(2)), i(JumpIfFalse(2))]);
        body.extend(between);
        body.extend([i(Ldar(0)), i(Add(2)), i(Add(2)), i(Add(2))]);
        body.extend([i(JumpIfFalse(3)), i(Jump(4))]);
        cases(body)
    };
    let found = |between: Vec<Ins>| {
        let mut code = vec![i(Smi(-1)), i(Star(2)), i(Label(0))];
        code.extend(ladder(between));
        code.extend([i(Label(9)), i(Ldar(0)), i(Add(2)), i(Star(0))]);
        code.extend([i(JumpIfTrue(10)), i(Return), i(Label(10)), i(JumpLoop(0))]);
        let mut w = World::new();
        let f = w.define_js(vec![func(vec![i(Return)]), func(code)])[1];
        w.js_call(f, 2, NO_CALLER, 6).unwrap();
        let (_disk, reader) = built(w.finish().0);
        reader.dispatchers(5, LONG).unwrap().dispatchers
    };
    assert_eq!(found(Vec::new())[0].handler_count, 4);
    for between in [vec![i(Store)], vec![i(CallFn(0))]] {
        let found = found(between.clone());
        assert!(found.is_empty(), "{between:?}: {found:#?}");
    }
}

/// A Wasm loop that runs `body` three times, with 3, 2 and 1 in local 0.
pub fn three_times(body: Asm) -> Asm {
    let mut x = Asm::new().const_(3).lset(0).loop_();
    x.ops.extend(body.ops);
    x.lget(0).const_(1).sub().lset(0).lget(0).br_if(0).end()
}

/// A stream with `count` modules, each of which calls one of three handlers in a
/// loop, which makes it a dispatcher.
pub fn dispatchers_of_modules(count: u32) -> Vec<u64> {
    let mut w = World::new();
    for nth in 0..count {
        let handler = || Asm::new().const_(nth as i32 + 1).drop_();
        let run = three_times(Asm::new().lget(0).call_indirect());
        let bodies = [handler(), handler(), handler(), handler(), run];
        let m = w.module(0, &bodies, 0);
        let inst = w.instance(m, Vec::new());
        w.call_export(inst, bodies.len() as u32 - 1).unwrap();
    }
    w.finish().0
}

/// The dispatchers of a module whose last function is called once.
fn wasm_found(imports: Vec<Bind>, bodies: &[Asm]) -> (Disk, StreamReader, Vec<Dispatcher>) {
    let mut w = World::new();
    let first = imports.len() as u32;
    let m = w.module(first, bodies, 0);
    let inst = w.instance(m, imports);
    w.call_export(inst, first + bodies.len() as u32 - 1)
        .unwrap();
    let (disk, reader) = built(w.finish().0);
    let found = reader.dispatchers(5, LONG).unwrap().dispatchers;
    (disk, reader, found)
}

#[test]
fn a_tail_call_is_no_choice_of_the_call_below_it() {
    let handler = || Asm::new().const_(1).drop_();
    // Handler 3 goes on to 4 and 4 to 5, all above one call.
    let chain = |run: Asm| {
        vec![
            handler(),
            handler(),
            handler(),
            Asm::new().return_call(4),
            Asm::new().return_call(5),
            handler(),
            three_times(run),
        ]
    };
    let indirect = chain(Asm::new().lget(0).call_indirect());
    let (_disk, reader, found) = wasm_found(Vec::new(), &indirect);
    assert_eq!((found.len(), found[0].handler_count), (1, 3), "{found:#?}");
    let names = choices(&reader, &found[0]);
    let names: Vec<&str> = names.iter().map(|n| n.as_deref().unwrap()).collect();
    assert_eq!(names, ["wasm:1:3", "wasm:1:2", "wasm:1:1"]);
    // One function called three times is no choice, whatever it goes on to.
    let (_disk, _reader, found) = wasm_found(Vec::new(), &chain(Asm::new().call(3)));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_tail_call_that_chooses_is_a_dispatcher_itself() {
    let handler = || Asm::new().const_(1).drop_();
    let pick = Asm::new().const_(0).load().return_call_indirect();
    let run = three_times(Asm::new().const_(0).lget(0).store().call(4));
    let bodies = [handler(), handler(), handler(), handler(), pick, run];
    let (_disk, reader, found) = wasm_found(Vec::new(), &bodies);
    assert_eq!(found.len(), 1, "{found:#?}");
    let best = &found[0];
    assert_eq!((best.function.function, best.form), (Some(4), "call"));
    let page = read(&reader, best, From::Start, 10, LONG);
    let names: Vec<&str> = page
        .choices
        .iter()
        .map(|c| c.handler.as_deref().unwrap())
        .collect();
    assert_eq!(names, ["wasm:1:3", "wasm:1:2", "wasm:1:1"]);
    let steps = all_steps(&reader, Detail::Instruction, 100);
    stands(&steps, best, &page.choices, true);
}

#[test]
fn a_host_function_that_calls_back_many_times_is_one_call() {
    let handler = || Asm::new().const_(1).drop_();
    let host = Bind::Host(std::rc::Rc::new(|w: &mut World, inst, _| {
        for f in [1, 2, 3] {
            w.enter(inst, f, NO_CALLER)?;
        }
        Ok(())
    }));
    let bodies = [
        handler(),
        handler(),
        handler(),
        three_times(Asm::new().call(0)),
    ];
    let (_disk, _reader, found) = wasm_found(vec![host], &bodies);
    assert!(found.is_empty(), "{found:#?}");
}
