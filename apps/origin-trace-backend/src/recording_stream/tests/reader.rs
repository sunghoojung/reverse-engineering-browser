//! The reader on disk: files, index, verdict, and the queries, each checked
//! against what the reference executor ran.
use super::{
    asm::Asm,
    cases::host,
    files::{Disk, StreamSpec},
    reference::World,
};
use crate::recording_stream::{
    code_cache::CodeCache,
    reader::{Place, StreamReader},
    source::Recording,
    steps::{Cursor, Detail, Item},
    walk::FuncKey,
};
use std::sync::Arc;

pub fn event(process: u32, sequence: u64) -> Vec<u64> {
    let mut words = vec![0u64; 40];
    words[0] = 3 << 32 | 9 << 48;
    words[2] = sequence;
    words[3] = 5_000 + sequence;
    words[5] = process as u64 | 7 << 32;
    words
}

/// The loop: function 1 counts `n` down, calling function 0 each time.
pub fn looped_world(n: i32, calls: u32) -> World {
    let bodies = [
        Asm::new().const_(1).drop_(),
        Asm::new()
            .const_(n)
            .lset(0)
            .loop_()
            .call(0)
            .lget(0)
            .const_(1)
            .sub()
            .lset(0)
            .lget(0)
            .br_if(0)
            .end(),
    ];
    let mut w = World::new();
    let m = w.module(0, &bodies, 0);
    let i = w.instance(m, Vec::new());
    for k in 0..calls {
        w.w.record(0x03, 0, &event(501, 100 + k as u64));
        let _ = w.call_export(i, 1);
    }
    w
}

pub fn looped(n: i32, calls: u32) -> (Vec<u64>, Vec<(u32, u32, u32)>) {
    looped_world(n, calls).finish()
}

/// Two JavaScript functions, each of its own script with its text stored, and
/// each run once from the host.
pub fn scripted() -> Vec<u64> {
    use super::{
        js_ref::{JI::*, func, i},
        reference::NO_CALLER,
    };
    let mut w = World::new();
    let fns = w.define_js(vec![
        func(vec![i(Ldar(0)), i(Return)]),
        func(vec![i(Ldar(0)), i(Return)]),
    ]);
    for f in fns {
        let _ = w.js_call(f, 2, NO_CALLER, 5);
    }
    w.finish().0
}

/// As `scripted`, with the scripts of the two functions written with a fifth
/// word that says where their text starts in its resource.
pub fn scripted_at(origins: [(i32, i32); 2]) -> Vec<u64> {
    use super::{
        js_ref::{JI::*, func, i},
        reference::NO_CALLER,
    };
    let mut w = World::new();
    let fns = w.define_js_at(
        vec![
            func(vec![i(Ldar(0)), i(Return)]),
            func(vec![i(Ldar(0)), i(Return)]),
        ],
        |number| origin_word(origins[number as usize]),
    );
    for f in fns {
        let _ = w.js_call(f, 2, NO_CALLER, 5);
    }
    w.finish().0
}

/// The fifth word of a `js_script`: the line offset in bits 31..0 and the
/// column offset in bits 63..32, each a 32-bit two's complement number.
pub fn origin_word((line, column): (i32, i32)) -> u64 {
    line as u32 as u64 | (column as u32 as u64) << 32
}

pub fn open(disk: &Disk, stream: u64) -> StreamReader {
    let recording = Recording::open(disk.session()).unwrap().unwrap();
    let reader = StreamReader::open(
        &recording,
        disk.session(),
        stream,
        Arc::new(CodeCache::new()),
    )
    .unwrap();
    reader.set_checkpoint_interval(8);
    reader
}

pub fn whole(words: Vec<u64>) -> (Disk, StreamReader) {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    (disk, reader)
}

fn triple(item: &Item) -> (u32, u32, u32) {
    (
        item.instance.expect("a Wasm step names its instance"),
        item.function.function.unwrap_or(0),
        item.offset.expect("an instruction has an offset"),
    )
}

const BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

pub fn all_steps(reader: &StreamReader, detail: Detail, page: usize) -> Vec<Item> {
    let mut out = Vec::new();
    let mut at = Cursor { step: 0, skip: 0 };
    loop {
        let got = reader
            .steps(Place::Step(at.step), at.skip, detail, page, BUDGET)
            .unwrap();
        assert!(got.items.len() <= page);
        out.extend(got.items);
        match got.next {
            Some(next) => at = next,
            None => return out,
        }
    }
}

/// Wherever a forward page starts, `previous` leads back over exactly the
/// items that stand before it.
#[test]
fn a_forward_page_says_where_the_page_before_it_ends() {
    let place = |i: &Item| (i.step, i.kind, i.depth, i.offset);
    for world in [
        looped_world(4, 2),
        super::js_cases::wasm_and_js(true, true),
        super::js_cases::throwing_world(true),
    ] {
        let (words, _) = world.finish();
        let count = words.len() as u64;
        let (_disk, reader) = whole(words);
        reader.build(None).unwrap();
        for detail in [Detail::Call, Detail::Branch, Detail::Instruction] {
            let one: Vec<_> = all_steps(&reader, detail, 1000).iter().map(place).collect();
            let steps = one.last().unwrap().0;
            let starts = (0..=steps + 2)
                .flat_map(|step| (0..3).map(move |skip| (Place::Step(step), skip)))
                .chain((0..=count).map(|word| (Place::Word(word), 0)));
            for (start, skip) in starts {
                let page = reader.steps(start, skip, detail, 4, BUDGET).unwrap();
                let mut joined: Vec<_> = page.items.iter().map(place).collect();
                let mut before = page.previous;
                while let Some(cursor) = before {
                    let back = reader.steps_before(cursor, detail, 5, BUDGET).unwrap();
                    joined.splice(0..0, back.items.iter().map(place));
                    before = back.previous;
                }
                assert_eq!(
                    joined,
                    one[..joined.len()],
                    "{detail:?} from {start:?} after {skip}"
                );
                assert!(
                    !page.items.is_empty() || joined.len() == one.len(),
                    "{detail:?} from {start:?} after {skip}: {:?} leads to {} of {}",
                    page.previous,
                    joined.len(),
                    one.len()
                );
            }
        }
    }
}

/// The same items read backward from the end, page by page.
pub fn all_back(reader: &StreamReader, detail: Detail, page: usize) -> Vec<Item> {
    let end = reader
        .steps(Place::Step(u64::MAX - 1), 0, Detail::Instruction, 1, BUDGET)
        .unwrap();
    assert!(end.at_end);
    let total = reader.progress().unwrap().indexed_steps + 1_000_000;
    let mut before = Cursor {
        step: total,
        skip: 0,
    };
    let mut out: Vec<Item> = Vec::new();
    for _ in 0..100_000 {
        let got = reader.steps_before(before, detail, page, BUDGET).unwrap();
        assert!(got.items.len() <= page);
        let mut joined = got.items;
        joined.extend(out);
        out = joined;
        match got.previous {
            Some(previous) => {
                assert!(
                    (previous.step, previous.skip) < (before.step, before.skip),
                    "a backward page made no progress: {previous:?} after {before:?}"
                );
                before = previous;
            }
            None => return out,
        }
    }
    panic!("a backward walk does not end");
}

#[test]
fn a_whole_stream_has_a_whole_verdict_and_every_answer_matches_the_executor() {
    let (words, truth) = looped(300, 3);
    let (_disk, reader) = whole(words);
    let verdict = reader.verdict(None).unwrap();
    assert!(verdict.whole, "{verdict:#?}");
    assert_eq!(verdict.coverage.map(|c| c.bits), Some(3));
    assert!(verdict.conditions.iter().all(|c| c.state == "pass"));
    let progress = reader.progress().unwrap();
    assert!(
        progress.complete && progress.checkpoints > 3,
        "{progress:?}"
    );

    // Every step, by pages, in the executor's order.
    let steps = all_steps(&reader, Detail::Instruction, 251);
    let got: Vec<_> = steps.iter().map(triple).collect();
    assert_eq!(got.len(), truth.len());
    assert_eq!(got, truth);

    // From the middle of the stream, forward and backward.
    let page = reader
        .steps(Place::Step(1234), 0, Detail::Instruction, 50, BUDGET)
        .unwrap();
    assert_eq!(
        page.items.iter().map(triple).collect::<Vec<_>>(),
        truth[1234..1284]
    );
    assert_eq!(
        page.next,
        Some(Cursor {
            step: 1284,
            skip: 0
        })
    );
    let back = reader
        .steps_before(
            Cursor {
                step: 5000,
                skip: 0,
            },
            Detail::Instruction,
            40,
            BUDGET,
        )
        .unwrap();
    assert_eq!(
        back.items.iter().map(triple).collect::<Vec<_>>(),
        truth[4960..5000]
    );
    assert_eq!(
        back.previous,
        Some(Cursor {
            step: 4960,
            skip: 0
        })
    );
    let whole_back = all_back(&reader, Detail::Instruction, 333);
    assert_eq!(whole_back.iter().map(triple).collect::<Vec<_>>(), truth);

    // Per-function counts.
    let key = FuncKey {
        wasm: true,
        id: 1,
        func: 1,
    };
    let summary = reader.function_summary(key, 10).unwrap().unwrap();
    let own = truth.iter().filter(|t| t.1 == 1).count() as u64;
    assert_eq!((summary.entered, summary.steps), (3, own));
    assert_eq!(summary.branches.len(), 1);
    let site = &summary.branches[0];
    assert!(site.loop_site);
    assert_eq!(site.outcomes, [(0, 3), (1, 3 * 299)]);
    assert_eq!(summary.callers.len(), 1);
    assert!(summary.callers[0].function.is_none(), "the host called it");
    assert_eq!(summary.callees.len(), 1);
    assert_eq!(
        (
            summary.callees[0]
                .function
                .as_ref()
                .unwrap()
                .function
                .unwrap_or(0),
            summary.callees[0].count
        ),
        (0, 900)
    );
    let leaf = reader
        .function_summary(
            FuncKey {
                wasm: true,
                id: 1,
                func: 0,
            },
            10,
        )
        .unwrap()
        .unwrap();
    assert_eq!(leaf.entered, 900);

    // Every execution of one site, with its outcome.
    let offset = site.offset;
    let wanted: Vec<u64> = truth
        .iter()
        .enumerate()
        .filter(|(_, t)| t.1 == 1 && t.2 == offset)
        .map(|(i, _)| i as u64)
        .collect();
    let mut hits = Vec::new();
    let mut after = None;
    loop {
        let page = reader
            .site(key, offset, after, 100, std::time::Duration::from_secs(30))
            .unwrap();
        hits.extend(page.hits);
        match page.next_after_step {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(hits.iter().map(|h| h.step).collect::<Vec<_>>(), wanted);
    assert_eq!(hits.iter().filter(|h| h.outcome == Some(0)).count(), 3);
    assert!(hits.iter().all(|h| h.outcome.is_some()));

    // Branch and call detail are the same execution at coarser grain: a
    // branch page holds the calls and returns too.
    let decided = |items: &[Item]| -> Vec<(u64, Option<u32>)> {
        let own = items.iter().filter(|i| i.outcome.is_some());
        own.map(|i| (i.step, i.outcome)).collect()
    };
    let branches = all_steps(&reader, Detail::Branch, 100);
    assert_eq!(decided(&branches).len(), 900);
    assert_eq!(decided(&branches), decided(&steps));
    let calls = all_steps(&reader, Detail::Call, 100);
    let place = |i: &Item| (i.step, i.kind, i.depth, i.offset);
    assert_eq!(
        branches
            .iter()
            .filter(|i| i.kind != "branch")
            .map(place)
            .collect::<Vec<_>>(),
        calls.iter().map(place).collect::<Vec<_>>()
    );
    let mut kinds = std::collections::BTreeMap::new();
    for item in &calls {
        *kinds.entry(item.kind).or_insert(0) += 1;
    }
    assert_eq!(kinds.get("call"), Some(&903), "{kinds:?}");
    assert_eq!(kinds.get("return"), Some(&903), "{kinds:?}");
}

#[test]
fn an_event_is_found_in_the_flow_with_the_stack_around_it() {
    let bodies = [Asm::new().call(0), Asm::new().call(1).call(1)];
    let mut w = World::new();
    let m = w.module(1, &bodies, 0);
    let i = w.instance(
        m,
        vec![host(|w, _, n| {
            w.w.record(0x03, 0, &event(501, 700 + n as u64));
            Ok(())
        })],
    );
    let _ = w.call_export(i, 2);
    let (words, truth) = w.finish();
    let (_disk, reader) = whole(words);
    assert!(reader.verdict(None).unwrap().whole);
    let at = reader
        .locate(501, 702)
        .unwrap()
        .expect("the second call's event");
    assert_eq!(at.event.sequence, 702);
    assert_eq!(at.stack.len(), 2);
    assert_eq!(at.stack[0].function.function, Some(2));
    assert_eq!(at.stack[1].function.function, Some(1));
    // Both calls of function 2 ran before the second event: its place is
    // after the instructions up to the second import call.
    assert!(at.step > 0 && (at.step as usize) < truth.len());
    assert!(reader.locate(501, 9999).unwrap().is_none());
    assert!(reader.locate(1, 702).unwrap().is_none());
}

#[test]
fn javascript_streams_answer_the_same_questions() {
    let (words, truth) = super::js_cases::countdown_world(40, false).finish();
    let (_disk, reader) = whole(words);
    let verdict = reader.verdict(None).unwrap();
    assert!(verdict.whole, "{verdict:#?}");
    let steps = all_steps(&reader, Detail::Instruction, 97);
    let got: Vec<_> = steps
        .iter()
        .map(|i| (u32::MAX, i.function.id, i.offset.unwrap()))
        .collect();
    assert_eq!(got, truth);
    assert!(
        steps
            .iter()
            .all(|i| i.instance.is_none() && i.function.kind == "js")
    );
    let key = FuncKey {
        wasm: false,
        id: 0,
        func: 0,
    };
    let summary = reader.function_summary(key, 5).unwrap().unwrap();
    assert_eq!(summary.entered, 1);
    let looping: Vec<_> = summary.branches.iter().filter(|b| b.loop_site).collect();
    assert_eq!(looping.len(), 1, "{summary:#?}");
    assert_eq!(looping[0].outcomes, [(1, 40)]);
    // The bit a return leaves in the stream is no decision.
    let returned: Vec<_> = all_steps(&reader, Detail::Branch, 97)
        .into_iter()
        .filter(|i| i.kind == "return")
        .collect();
    assert_eq!(returned.len(), 41);
    assert!(returned.iter().all(|i| i.outcome.is_none()));
    for branch in &summary.branches {
        assert!(
            returned
                .iter()
                .all(|i| i.function.id != 0 || i.offset != Some(branch.offset))
        );
    }
    assert_eq!(summary.callees.len(), 1);
    assert_eq!(summary.callees[0].count, 40);
    assert!(summary.function.script_id.is_some());
}

pub fn summary_text(reader: &StreamReader) -> String {
    let mut out = String::new();
    for (desc, entered, steps) in reader.functions(None, None, None, 100).unwrap() {
        let key = FuncKey {
            wasm: desc.kind == "wasm",
            id: desc.id,
            func: desc.function.unwrap_or(0),
        };
        let summary = reader.function_summary(key, 10).unwrap().unwrap();
        out.push_str(&format!(
            "{desc:?} {entered} {steps} {:?} {:?} {:?}\n",
            summary.branches, summary.callers, summary.callees
        ));
    }
    out
}

#[test]
fn an_index_built_in_slices_or_while_the_stream_grows_is_one_index() {
    let (words, _) = looped(200, 4);
    let (_disk, one_shot) = whole(words.clone());
    one_shot.build(None).unwrap();
    let wanted = summary_text(&one_shot);
    assert!(wanted.contains("entered") || !wanted.is_empty());

    // Slices of no time: each call does one unit of work and a checkpoint.
    let (_disk2, sliced) = whole(words.clone());
    let mut calls = 0;
    loop {
        let report = sliced.build(Some(std::time::Duration::ZERO)).unwrap();
        calls += 1;
        if report.reached_end || calls > 100_000 {
            break;
        }
    }
    assert!(calls > 20, "the builder stopped after {calls} calls");
    assert_eq!(summary_text(&sliced), wanted);
    assert!(sliced.verdict(None).unwrap().whole);

    // A stream that grows: the index of each prefix is whole up to its
    // words, and the last build agrees with the one-shot.
    let disk = Disk::new();
    let mut cuts: Vec<usize> = (1..words.len()).step_by(words.len() / 7 + 1).collect();
    cuts.push(words.len());
    for (n, cut) in cuts.iter().enumerate() {
        let last = n + 1 == cuts.len();
        let mut spec = StreamSpec::new(
            1,
            words[..*cut].to_vec(),
            if last { "ended" } else { "writing" },
        );
        spec.open_chunk = !last;
        disk.write(&[spec], last);
        let reader = open(&disk, 1);
        let report = reader.build(None).unwrap();
        assert!(report.error.is_none(), "cut at {cut}: {:?}", report.error);
        let verdict = reader.verdict(Some(std::time::Duration::ZERO)).unwrap();
        assert_eq!(verdict.whole, last, "cut at {cut}: {verdict:#?}");
        if last {
            assert_eq!(summary_text(&reader), wanted);
        }
    }
}

/// Items that share a step (a return and the next call, a long unwinding)
/// are never lost or repeated at a page boundary, going either way.
#[test]
fn pages_of_any_size_cut_the_same_walk_in_both_directions() {
    let worlds: Vec<(&str, World)> = vec![
        ("loop", looped_world(30, 2)),
        (
            "js and wasm, both throw",
            super::js_cases::wasm_and_js(true, true),
        ),
        ("js and wasm", super::js_cases::wasm_and_js(false, false)),
        ("js unwinding", super::js_cases::throwing_world(true)),
    ];
    for (name, world) in worlds {
        let (words, _) = world.finish();
        let (_disk, reader) = whole(words);
        assert!(reader.verdict(None).unwrap().whole, "{name}");
        for detail in [Detail::Call, Detail::Branch, Detail::Instruction] {
            let one = all_steps(&reader, detail, 1000);
            assert!(!one.is_empty(), "{name} {detail:?}");
            for page in [1usize, 2, 3, 7, 50] {
                let forward = all_steps(&reader, detail, page);
                assert_eq!(
                    forward.len(),
                    one.len(),
                    "{name} {detail:?} forward page {page}"
                );
                let back = all_back(&reader, detail, page);
                assert_eq!(
                    back.len(),
                    one.len(),
                    "{name} {detail:?} backward page {page}"
                );
                for (a, b) in one.iter().zip(&back) {
                    assert_eq!(
                        (a.step, a.kind, a.depth, a.offset),
                        (b.step, b.kind, b.depth, b.offset)
                    );
                }
            }
        }
    }
}
