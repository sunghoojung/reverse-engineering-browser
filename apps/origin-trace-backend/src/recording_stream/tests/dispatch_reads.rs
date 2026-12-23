//! Dispatchers while the index is being built, over damage, and while the
//! stream grows: an answer says what it rests on, and pages that do not belong
//! together are refused.
use super::{
    dispatch_small::{LONG, built, countdown, key_of, read, switch},
    files::{Disk, StreamSpec},
    js_ref::{JI::*, func, i},
    reader::{open, whole},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::{
    build::build,
    code_cache::CodeCache,
    dispatch::{Choice, Dispatcher, From, PageCursor},
    error::{Reason, Result},
    index::Index,
    reader::StreamReader,
    source::{MemorySource, WordSource},
    steps::Item,
    walk::FuncKey,
};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

/// Builds the index as the service does, a slice of time after another.
pub fn build_in_slices(reader: &StreamReader, slice: Duration) {
    while !reader.build(Some(slice)).unwrap().reached_end {}
}

/// Every execution of a dispatcher's first instruction, page by page.
pub fn runs(reader: &StreamReader, d: &Dispatcher) -> Vec<u64> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let page = reader
            .site(key_of(d), d.offset, after, 100, Duration::from_secs(60))
            .unwrap();
        out.extend(page.hits.iter().map(|h| h.step));
        match page.next_after_step {
            Some(step) => after = Some(step),
            None => return out,
        }
    }
}

/// Checks the place of every choice against the executed instructions, which
/// another reading of the same stream lists: the handler's first instruction
/// stands at the choice's step, after the one that chose it, and the frames
/// below are as many as the choice says. `tail` when the dispatcher's own frame
/// makes way for the handler.
pub fn stands(all: &[Item], d: &Dispatcher, choices: &[Choice], tail: bool) {
    let at = |step: u64| {
        let found = all.partition_point(|item| item.step < step);
        let item = &all[found];
        assert_eq!(item.step, step, "an instruction stands at every step");
        item
    };
    for choice in choices {
        let (before, first) = (at(choice.step - 1), at(choice.step));
        assert_eq!(before.function.id, d.function.id, "{choice:?}");
        assert_eq!(before.function.function, d.function.function);
        assert_eq!(before.depth, choice.depth, "{choice:?}");
        let Some(handler) = &choice.handler else {
            continue;
        };
        if let Some(offset) = handler.strip_prefix("at:") {
            assert_eq!(first.offset.unwrap().to_string(), offset, "{choice:?}");
            assert_eq!(first.depth, choice.depth);
            assert_eq!(first.function.id, d.function.id);
        } else {
            let id = match first.function.kind {
                "wasm" => format!(
                    "wasm:{}:{}",
                    first.function.id,
                    first.function.function.unwrap()
                ),
                _ => format!("js:{}", first.function.id),
            };
            assert_eq!(id, *handler, "{choice:?}");
            assert_eq!(first.depth, choice.depth + !tail as u32, "{choice:?}");
        }
    }
}

#[test]
fn an_index_built_in_slices_holds_every_choice_and_every_run_of_a_site() {
    // Many choices in every word: a word holds 62 decisions, and each turn of
    // the loop takes four.
    let ladder = vec![
        i(Ldar(0)),
        i(Add(2)),
        i(JumpIfFalse(1)),
        i(Ldar(0)),
        i(Add(2)),
        i(Add(2)),
        i(JumpIfFalse(2)),
        i(Smi(44)),
        i(Star(3)),
        i(Jump(9)),
        i(Label(1)),
        i(Smi(11)),
        i(Star(3)),
        i(Jump(9)),
        i(Label(2)),
        i(Smi(22)),
        i(Star(3)),
        i(Jump(9)),
    ];
    let words = countdown(ladder, 400).finish().0;
    let (_one, whole_reader) = built(words.clone());
    let (_two, sliced) = whole(words);
    build_in_slices(&sliced, Duration::ZERO);
    let index = sliced.progress().unwrap();
    assert!(index.complete && index.checkpoints > 10, "{index:?}");
    let best = whole_reader.dispatchers(1, LONG).unwrap().dispatchers;
    let again = sliced.dispatchers(1, LONG).unwrap().dispatchers;
    assert_eq!(best[0].executions, 400);
    assert_eq!(best[0].handlers, again[0].handlers);
    let steps = |reader: &StreamReader| -> Vec<u64> {
        let page = read(reader, &best[0], From::Start, 1000, LONG);
        assert!(page.exhausted);
        page.choices.iter().map(|c| c.step).collect()
    };
    assert_eq!(steps(&sliced), steps(&whole_reader));
    assert_eq!(steps(&sliced).len(), 400);
    assert_eq!(runs(&sliced, &best[0]), runs(&whole_reader, &best[0]));
    assert_eq!(runs(&sliced, &best[0]).len(), 400);
}

/// Behind the last checkpoint stands everything the builder has not reached,
/// which can be nearly all of a long stream. A read has its budget there too,
/// says that it is not over, and goes on where the builder is by then.
#[test]
fn a_read_past_what_is_indexed_ends_with_its_budget() {
    let words = countdown(switch(), 400).finish().0;
    let (_one, built) = built(words.clone());
    let best = built.dispatchers(1, LONG).unwrap().dispatchers.remove(0);
    let all = runs(&built, &best);
    assert_eq!(all.len(), 400);
    let (_two, reader) = whole(words);
    let site = |after: Option<u64>, budget: Duration| {
        reader
            .site(key_of(&best), best.offset, after, 1000, budget)
            .unwrap()
    };
    // Slices until the function is defined, with nearly all of it ahead.
    while site(None, Duration::ZERO).not_yet {
        reader.build(Some(Duration::ZERO)).unwrap();
    }
    let indexed = reader.progress().unwrap();
    assert!(
        !indexed.complete && indexed.indexed_steps < 100,
        "{indexed:?}"
    );
    // From the last checkpoint on, with no time and with enough.
    let from = indexed.indexed_steps;
    let short = site(Some(from), Duration::ZERO);
    assert!(short.hits.len() < 10, "it read {} runs", short.hits.len());
    assert!(!short.exhausted && !short.index_complete);
    assert!(short.next_after_step.unwrap() >= from);
    let long = site(None, LONG);
    assert!(long.exhausted && !long.index_complete);
    assert_eq!(long.hits.len(), 400);
    // Nothing is lost by stopping there, and nothing comes twice.
    let (mut steps, mut after) = (Vec::new(), None);
    loop {
        let page = site(after, Duration::ZERO);
        steps.extend(page.hits.iter().map(|h| h.step));
        after = page.next_after_step;
        if after.is_none() {
            break;
        }
        reader.build(Some(Duration::from_millis(1))).unwrap();
    }
    assert_eq!(steps, all);
}

/// A stream that holds its first words until somebody has looked `looks` times,
/// and then all of them: a producer that writes while a builder runs.
struct Growing {
    words: MemorySource,
    held: u64,
    looks: AtomicU64,
}

impl WordSource for Growing {
    fn len(&self) -> u64 {
        let left = self.looks.load(Ordering::Relaxed);
        self.looks.store(left.saturating_sub(1), Ordering::Relaxed);
        if left > 0 {
            self.held
        } else {
            self.words.len()
        }
    }
    fn read(&self, first: u64, out: &mut [u64]) -> Result<usize> {
        self.words.read(first, out)
    }
    fn growing(&self) -> bool {
        true
    }
}

#[test]
fn a_slice_of_the_builder_ends_though_the_stream_grows() {
    let words = countdown(switch(), 3000).finish().0;
    let total = words.len() as u64;
    let source = Growing {
        words: MemorySource(words),
        held: total - 2000,
        looks: AtomicU64::new(u64::MAX),
    };
    let folder = tempfile::tempdir().unwrap();
    let mut index = Index::open(&folder.path().join("1.sqlite")).unwrap();
    let codes = CodeCache::new();
    let built = build(&source, &codes, &mut index, None).unwrap();
    assert_eq!(built.words_read, total - 2000);
    // The rest is written after the slice has looked once, or twice.
    for looks in [1, 2] {
        source.looks.store(looks, Ordering::Relaxed);
        let slice = build(&source, &codes, &mut index, Some(Duration::ZERO)).unwrap();
        assert!(slice.words_read < total - 1900, "{slice:?}");
    }
    let rest = build(&source, &codes, &mut index, None).unwrap();
    assert!(rest.drained && rest.error.is_none(), "{rest:?}");
}

/// Many functions, each with a switch of its own that ran.
pub fn many(n: u32) -> World {
    let mut w = World::new();
    let mut code = vec![i(Smi(-1)), i(Star(2)), i(Label(0))];
    code.extend(switch());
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
    for f in w.define_js((0..n).map(|_| func(code.clone())).collect()) {
        w.js_call(f, 2, NO_CALLER, 6).unwrap();
    }
    w
}

#[test]
fn the_ranking_does_not_wait_for_the_builder_and_says_when_its_time_ran_out() {
    let (_disk, reader) = built(many(20).finish().0);
    let all = reader.dispatchers(20, LONG).unwrap();
    assert_eq!((all.examined_functions, all.candidate_functions), (20, 20));
    assert!(all.complete && !all.budget_exhausted);
    assert_eq!(all.dispatchers.len(), 20);
    let short = reader.dispatchers(20, Duration::ZERO).unwrap();
    assert_eq!(
        (short.examined_functions, short.candidate_functions),
        (1, 20)
    );
    assert!(short.budget_exhausted && !short.complete);
    // The builder holds the index for a slice at a time.
    let (began, held) = (Instant::now(), Duration::from_secs(3));
    let (locked, wait) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            reader
                .with_index(|_| {
                    locked.send(()).unwrap();
                    std::thread::sleep(held);
                    Ok(())
                })
                .unwrap()
        });
        wait.recv().unwrap();
        assert!(reader.dispatchers(20, LONG).unwrap().complete);
        let best = &all.dispatchers[0];
        assert!(read(&reader, best, From::Start, 10, LONG).exhausted);
        assert!(began.elapsed() < held, "{:?}", began.elapsed());
    });
}

#[test]
fn a_ranking_over_a_damaged_stream_names_the_first_place_it_cannot_read() {
    let mut words = many(3).finish().0;
    // The definitions come first and are most of the words.
    let at = words.len() - 8;
    words[at] = u64::MAX;
    let (_disk, reader) = built(words);
    let ranking = reader.dispatchers(5, LONG).unwrap();
    let damage = ranking.progress.error.expect("the index says why it ended");
    assert!(!ranking.dispatchers.is_empty() && !ranking.complete);
    let first = &ranking.dispatchers[0];
    let error = reader
        .dispatch_sequence(key_of(first), first.offset, From::Start, 1000, LONG)
        .unwrap_err();
    let place = error.pos.unwrap();
    assert_eq!(
        (damage.reason, damage.word, damage.bits, damage.message),
        (
            error.reason.name(),
            Some(place.word),
            Some(place.bits),
            error.message
        )
    );
}

/// A loop with two handlers in its body that calls one of many functions
/// otherwise: which of the two a branch goes on to shows only once the call has
/// entered enough of them. It runs `times` times.
pub fn inlined(times: u32) -> (Vec<u64>, FuncKey) {
    let mut fns: Vec<_> = (0..12).map(|_| func(vec![i(Return)])).collect();
    let body = vec![
        i(Ldar(0)),
        i(Switch(vec![1, 2], 1)),
        i(CallAcc),
        i(Jump(9)),
        i(Label(1)),
        i(Smi(11)),
        i(Jump(9)),
        i(Label(2)),
        i(Smi(22)),
        i(Jump(9)),
    ];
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
    fns.push(func(code));
    let mut w = World::new();
    let id = *w.define_js(fns).last().unwrap();
    for _ in 0..times {
        w.js_call(id, 2, NO_CALLER, 11).unwrap();
    }
    let key = FuncKey {
        wasm: false,
        id,
        func: 0,
    };
    (w.finish().0, key)
}

#[test]
fn a_page_is_refused_when_the_index_has_changed_what_a_place_chooses_between() {
    let (words, key) = inlined(1);
    let (_disk, reader) = built(words.clone());
    let best = &reader.dispatchers(1, LONG).unwrap().dispatchers[0];
    assert_eq!((best.form, best.executions), ("branch", 11));
    let handlers = |choices: &[Choice]| -> Vec<Option<String>> {
        choices.iter().map(|c| c.handler.clone()).collect()
    };
    let whole = handlers(&read(&reader, best, From::Start, 100, LONG).choices);
    let (mut refused, mut joined) = (0, 0);
    for cut in 1..words.len() {
        // The stream as it was, a page of it, and then the rest.
        let disk = Disk::new();
        let mut early = StreamSpec::new(1, words[..cut].to_vec(), "writing");
        early.open_chunk = true;
        disk.write(&[early], false);
        let reader = open(&disk, 1);
        reader.build(None).unwrap();
        let Ok(page) = reader.dispatch_sequence(key, best.offset, From::Start, 1, LONG) else {
            continue;
        };
        let Some(cursor) = &page.next_cursor else {
            continue;
        };
        disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
        let built = reader.build(None).unwrap();
        assert!(built.error.is_none(), "cut at {cut}: {:?}", built.error);
        let from = From::Page(PageCursor::parse(cursor).unwrap());
        match reader.dispatch_sequence(key, best.offset, from, 100, LONG) {
            Ok(rest) => {
                let mut all = handlers(&page.choices);
                all.extend(handlers(&rest.choices));
                assert_eq!(all, whole, "cut at {cut}");
                joined += 1;
            }
            Err(error) => {
                assert_eq!(error.reason, Reason::Changed, "cut at {cut}: {error}");
                refused += 1;
            }
        }
    }
    assert!(refused > 0 && joined > 0, "{refused} refused, {joined} not");
    // A step is not a page: it says where to begin and nothing about handlers.
    let from = From::Step(0);
    assert_eq!(read(&reader, best, from, 100, LONG).choices.len(), 11);
    for text in ["", "1", "1.2", "x.0123456789abcdef", "1.+123456789abcde"] {
        assert_eq!(PageCursor::parse(text), None, "{text}");
    }
}
