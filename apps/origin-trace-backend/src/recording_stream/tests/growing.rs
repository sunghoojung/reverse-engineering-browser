//! The index of a stream that is still being written. The walk runs straight
//! code after the last word on the code alone, and the next word can say that
//! the code did not run: a call that entered a function has its record after
//! the call, a throw its record after the instruction that threw. So a build
//! that ends there must not go on from a place the next word takes back.
use super::{
    asm::Asm,
    dispatch_reads::{inlined, runs},
    dispatch_small::{LONG, countdown, key_of, read, switch, three_times},
    files::{Disk, StreamSpec},
    js_cases,
    js_ref::{JI::*, func, i},
    reader::{all_steps, looped_world, open, summary_text, whole},
    reference::{NO_CALLER, World},
    writer::header,
};
use crate::recording_stream::{
    dispatch::{Choice, From, PageCursor},
    reader::StreamReader,
    steps::Detail,
    words::{Word, classify, kind},
};

/// A bytecode that calls out twice, as a built-in with a callback does, right
/// before one that takes a decision. Between the calls the frame waits, and
/// goes on from there without a step.
fn two_calls_of_one_bytecode() -> World {
    let mut w = World::new();
    let body = || func(vec![i(Ldar(0)), i(Return)]);
    let fns = w.define_js(vec![body(), body()]);
    // The first run also writes the realm the functions belong to.
    let _ = w.js_call(fns[1], 2, NO_CALLER, 0);
    // After the trace bytecode every function starts with.
    let caller = 1;
    w.w.entry(2, fns[0], NO_CALLER);
    for _ in 0..2 {
        w.w.entry(1, fns[1], caller);
        w.w.bit(false);
    }
    w.w.bit(false);
    w
}

fn worlds() -> Vec<(&'static str, World)> {
    vec![
        ("calls", js_cases::countdown_world(3, false)),
        (
            "calls through a builtin",
            js_cases::countdown_world(3, true),
        ),
        ("a throw", js_cases::throwing_world(true)),
        ("a throw nothing catches", js_cases::throwing_world(false)),
        ("js and wasm", js_cases::wasm_and_js(false, false)),
        ("js and wasm, both throw", js_cases::wasm_and_js(true, true)),
        ("two calls of one bytecode", two_calls_of_one_bytecode()),
        ("wasm", looped_world(4, 2)),
    ]
}

/// The same stream with a time and an empty branch word before every entry of
/// a JavaScript function. V8 writes the definition of a function there, when
/// it first runs: words between a call and its entry that say nothing of it.
fn with_words_before_entries(words: &[u64]) -> Vec<u64> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let mut taken = 1;
        match classify(words[at]) {
            Word::Entry(_) => out.extend([header(kind::TIME, 1, 0), 5_000, 1]),
            Word::Header(h) => taken += h.count as usize,
            _ => {}
        }
        let index = out.len();
        out.extend_from_slice(&words[at..at + taken]);
        if matches!(classify(words[at]), Word::Header(h) if h.kind == kind::STREAM_END) {
            // It names its own place.
            out[index + 1] = index as u64;
        }
        at += taken;
    }
    out
}

/// Writes the first `cut` words, or all of them, and builds the index on.
fn grow(disk: &Disk, words: &[u64], cut: usize, name: &str) {
    let last = cut == words.len();
    let state = if last { "ended" } else { "writing" };
    let mut spec = StreamSpec::new(1, words[..cut].to_vec(), state);
    spec.open_chunk = !last;
    disk.write(&[spec], last);
    let report = open(disk, 1).build(None).unwrap();
    assert!(
        report.error.is_none(),
        "{name}, {cut} of {} words: {:?}",
        words.len(),
        report.error
    );
    assert!(report.reached_end, "{name}, {cut} words");
}

/// Counts, order and depth of everything the finished stream holds.
fn answers(disk: &Disk) -> String {
    let reader = open(disk, 1);
    let steps: Vec<_> = all_steps(&reader, Detail::Instruction, 1000)
        .iter()
        .map(|s| (s.step, s.kind, s.depth, s.offset))
        .collect();
    format!("{}{steps:?}", summary_text(&reader))
}

#[test]
fn a_stream_cut_after_any_word_is_indexed_on_as_if_it_was_never_cut() {
    for (name, world) in worlds() {
        let words = with_words_before_entries(&world.finish().0);
        let (whole_disk, reader) = whole(words.clone());
        reader.build(None).unwrap();
        let wanted = answers(&whole_disk);

        // One cut, at every place of the last words, where the code runs: the
        // definitions come first.
        for cut in words.len().saturating_sub(80)..words.len() {
            let disk = Disk::new();
            grow(&disk, &words, cut, name);
            grow(&disk, &words, words.len(), name);
            assert_eq!(answers(&disk), wanted, "{name}, cut after {cut} words");
        }

        // Every cut, one after the other.
        let disk = Disk::new();
        for cut in 1..=words.len() {
            grow(&disk, &words, cut, name);
        }
        assert_eq!(answers(&disk), wanted, "{name}, a word at a time");
    }
}

/// An interpreter whose loop calls a function that leaves with a tail call to
/// the handler. It runs twice: from the second time on, every handler is known.
fn tail_calls() -> World {
    let handler = || Asm::new().const_(1).drop_();
    let pick = Asm::new().const_(0).load().return_call_indirect();
    let run = three_times(Asm::new().const_(0).lget(0).store().call(4));
    let mut w = World::new();
    let m = w.module(
        0,
        &[handler(), handler(), handler(), handler(), pick, run],
        0,
    );
    let inst = w.instance(m, Vec::new());
    for _ in 0..2 {
        w.call_export(inst, 5).unwrap();
    }
    w
}

fn choice(c: &Choice) -> (u64, u32, Option<String>) {
    (c.step, c.depth, c.handler.clone())
}

/// What the reader says of the first dispatcher, with everything counted.
fn dispatcher(reader: &StreamReader) -> String {
    let ranking = reader.dispatchers(3, LONG).unwrap();
    assert!(ranking.complete);
    let best = &ranking.dispatchers[0];
    let page = read(reader, best, From::Start, 1000, LONG);
    let choices: Vec<_> = page.choices.iter().map(choice).collect();
    let summary = summary_text(reader);
    let found = &ranking.dispatchers;
    format!("{found:?} {choices:?} {:?} {summary}", runs(reader, best))
}

/// The builder's two rules in one walk: it stops when its time is up, once in
/// every word here, and it goes no further than the last word settles. A read
/// of the stream in between says nothing that the rest of it takes back.
#[test]
fn a_growing_stream_built_in_slices_never_names_a_wrong_handler() {
    let programs = [
        ("a switch", countdown(switch(), 12).finish().0),
        ("calls and cases", inlined(2).0),
        ("tail calls", tail_calls().finish().0),
    ];
    for (name, words) in programs {
        let words = with_words_before_entries(&words);
        let (_disk, reader) = whole(words.clone());
        reader.build(None).unwrap();
        let wanted = dispatcher(&reader);
        let best = &reader.dispatchers(1, LONG).unwrap().dispatchers[0];
        let all = read(&reader, best, From::Start, 1000, LONG).choices;
        let all: Vec<_> = all.iter().map(choice).collect();
        let all_runs = runs(&reader, best);
        // A page from the start that holds to these handlers.
        let first = read(&reader, best, From::Start, 1, LONG).next_cursor;
        let reading = first.unwrap().split_once('.').unwrap().1.to_owned();
        let start = PageCursor::parse(&format!("0.{reading}")).unwrap();

        let disk = Disk::new();
        let mut seen = 0;
        for cut in 1..=words.len() {
            let last = cut == words.len();
            let state = if last { "ended" } else { "writing" };
            let mut spec = StreamSpec::new(1, words[..cut].to_vec(), state);
            spec.open_chunk = !last;
            disk.write(&[spec], last);
            let reader = open(&disk, 1);
            reader.set_checkpoint_interval(1);
            let mut before = None;
            loop {
                let report = reader.build(Some(std::time::Duration::ZERO)).unwrap();
                assert!(report.error.is_none(), "{name} {cut}: {:?}", report.error);
                // At the end of the words there is no time to say so.
                if report.reached_end || before == Some(report.indexed) {
                    break;
                }
                before = Some(report.indexed);
            }
            // Refused while the place still chooses between other handlers, and
            // nothing to say of it before the function is defined.
            let from = From::Page(start);
            let Ok(page) = reader.dispatch_sequence(key_of(best), best.offset, from, 1000, LONG)
            else {
                continue;
            };
            if page.form.is_none() {
                assert!(page.choices.is_empty() && !page.exhausted);
                continue;
            }
            let now: Vec<_> = page.choices.iter().map(choice).collect();
            assert_eq!(now, all[..now.len()], "{name}, {cut} words");
            let ran = runs(&reader, best);
            assert_eq!(ran, all_runs[..ran.len()], "{name}, {cut} words");
            seen += 1;
        }
        assert!(seen > 2, "{name}: {seen}");
        assert_eq!(dispatcher(&open(&disk, 1)), wanted, "{name}");
    }
}
