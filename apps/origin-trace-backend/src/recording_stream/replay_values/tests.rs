use super::*;
use crate::recording_stream::{
    reader::StreamReader,
    steps::Detail,
    tests::{
        asm::Asm,
        dispatch_small::{built, switched},
        reader::all_steps,
        reference::World,
    },
    words::{Word, classify, kind},
    wtf8::utf16_sha256,
};
use serde_json::json;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(60);
/// The script of the only function of `switched()`.
pub(crate) const F0: &[u8] = b"function f0(a) { return a + 0; }";

fn later() -> Instant {
    Instant::now() + LONG
}

/// The folder of a replay with two places in one script and one in a module.
fn folder(rows: &[u8]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, bytes: &[u8]| std::fs::write(folder.path().join(name), bytes).unwrap();
    write("values.jsonl", rows);
    let recipe = json!({
        "schema": "reb-replay-values-v1",
        "javascript": [
            {"site": {"source_sha256": "aa", "anchor_offset": 90}, "names": ["pc", "stack"]},
            {"site": {"source_sha256": "aa", "anchor_offset": 7}, "names": []},
        ],
        "wasm": [{
            "module_sha256": "bb", "site": {"dispatch_module_offset": 129}, "locals": [3],
            "memory": [
                {"memory_index": 0, "base": {"kind": "local", "local_index": 2},
                 "adjustment": -16, "length": 4, "width": 4},
                {"memory_index": 0, "base": {"kind": "constant", "value": "1024"},
                 "adjustment": 0, "length": 8, "width": 1},
            ],
        }],
    });
    write("input-values.json", recipe.to_string().as_bytes());
    let found = json!({"values": {
        "states": 4, "file_is_truncated": true,
        "sites": [
            {"found": true, "offset": 88, "states": 3, "problem": ""},
            {"found": false, "offset": -1, "states": 0, "problem": "no such place"},
            {"found": true, "offset": 129, "states": 1, "problem": ""},
        ],
    }});
    write("replay.json", found.to_string().as_bytes());
    folder
}

fn row(word: u64, bits: u32, site: u32, pause: u64, values: &str) -> String {
    format!(
        "{{\"word\":{word},\"bits\":{bits},\"site\":{site},\"step\":{pause},\"values\":[{values}]}}\n"
    )
}

fn four() -> Vec<u8> {
    [
        row(10, 3, 0, 0, r#"1,[1,"],[\"",{"a":[2]}]"#),
        row(10, 9, 2, 0, "4,17,-0,\"00ff\",null"),
        row(25, 0, 0, 1, "undefined,\"<no such name here>\""),
        row(40, 1, 0, 2, "NaN,\"end\""),
    ]
    .concat()
    .into_bytes()
}

fn places(rows: &[Row]) -> Vec<(u32, u64)> {
    rows.iter().map(|row| (row.site, row.pause)).collect()
}

#[test]
fn a_row_is_handed_on_as_the_replay_wrote_it() {
    let folder = folder(&four());
    let mut values = Values::open(folder.path()).unwrap().unwrap();
    assert_eq!((values.rows, values.file_is_truncated), (4, true));
    let [first, second, third] = &values.sites[..] else {
        panic!("{:?}", values.sites);
    };
    assert_eq!((first.kind, first.names.len()), ("js", 2));
    assert_eq!((first.offset, first.paused_at), (Some(90), Some(88)));
    assert_eq!((second.paused_at, second.pauses), (None, 0));
    assert_eq!(second.problem.as_deref(), Some("no such place"));
    assert_eq!(third.sha256.as_deref(), Some("bb"));
    assert_eq!(
        third.names,
        [
            "position",
            "opcode",
            "local 3",
            "4 bytes of memory 0 at local 2 - 16",
            "8 bytes of memory 0 at 1024",
        ]
    );

    let page = values.page(0, None, 10, later()).unwrap();
    assert_eq!(page.next, None);
    assert_eq!(places(&page.rows), [(0, 0), (2, 0), (0, 1), (0, 2)]);
    let texts: Vec<_> = page
        .rows
        .iter()
        .map(|r| r.values.clone().unwrap())
        .collect();
    assert_eq!(texts[0], ["1", r#"[1,"],[\"",{"a":[2]}]"#]);
    assert_eq!(texts[1], ["4", "17", "-0", "\"00ff\"", "null"]);
    assert_eq!(texts[2], ["undefined", "\"<no such name here>\""]);
    assert_eq!(texts[3], ["NaN", "\"end\""]);
}

#[test]
fn a_surrogate_that_stands_alone_is_written_as_its_escape() {
    let mut line = br#"{"word":1,"bits":0,"site":0,"step":0,"values":[""#.to_vec();
    line.extend([0xed, 0xa0, 0xbd]);
    line.extend("é😀".as_bytes());
    line.extend([0xed, 0xb8, 0x80]);
    line.extend(b"\"]}\n");
    let row = read_row(&mut &line[..], 0).unwrap();
    assert_eq!(row.values.unwrap(), ["\"\\ud83dé😀\\ude00\""]);
}

#[test]
fn pages_follow_each_other_and_a_word_is_found() {
    let folder = folder(&four());
    let mut values = Values::open(folder.path()).unwrap().unwrap();
    for site in [None, Some(0), Some(1), Some(2)] {
        let whole = values.page(0, site, 10, later()).unwrap().rows;
        for (limit, deadline) in [(1, later()), (10, Instant::now())] {
            let (mut from, mut read) = (Some(0), Vec::new());
            while let Some(at) = from {
                assert!(values.is_a_start(at).unwrap());
                assert!(at == 0 || !values.is_a_start(at - 1).unwrap());
                let page = values.page(at, site, limit, deadline).unwrap();
                read.extend(page.rows);
                from = page.next;
            }
            assert_eq!(read, whole, "site {site:?}, {limit} at a time");
        }
    }
    for (word, first) in [(0, 0), (10, 0), (11, 2), (25, 2), (26, 3), (40, 3)] {
        let at = values.row_at_word(word).unwrap();
        let page = values.page(at, None, 1, later()).unwrap();
        let expected = values.page(0, None, 10, later()).unwrap().rows[first].clone();
        assert_eq!(page.rows, [expected], "from word {word}");
    }
    let end = values.row_at_word(41).unwrap();
    let page = values.page(end, None, 1, later()).unwrap();
    assert!(page.rows.is_empty() && page.next.is_none());
    assert!(!values.is_a_start(end + 1).unwrap());
}

/// One row is as large as what the page held. Above the limit the answer has
/// its place and its size, and goes on with the row behind it.
#[test]
fn a_row_too_large_to_hand_on_says_its_size() {
    let long = format!("\"{}\"", "x".repeat(MOST_ROW as usize));
    let rows = row(1, 0, 0, 0, &long) + &row(2, 0, 0, 1, "5");
    let folder = folder(rows.as_bytes());
    let mut values = Values::open(folder.path()).unwrap().unwrap();
    let page = values.page(0, None, 10, later()).unwrap();
    assert_eq!(
        page.rows.len(),
        1,
        "a page ends behind the row that fills it"
    );
    assert_eq!(page.rows[0].values, None);
    // The values, and the `]}` and line end behind them.
    assert_eq!(page.rows[0].values_bytes, Some(long.len() as u64 + 3));
    let next = values.page(page.next.unwrap(), None, 10, later()).unwrap();
    assert_eq!(places(&next.rows), [(0, 1)]);
}

#[test]
fn a_damaged_file_is_refused_with_the_place() {
    let good = row(1, 0, 0, 0, "5");
    for (bad, why) in [
        (
            "{\"word\":2,\"bits\":0,\"site\":0,\"step\":1,\"values\":[5",
            "does not end",
        ),
        (
            "{\"word\":2,\"bits\":0,\"site\":0,\"step\":1,\"values\":[5\n",
            "do not end",
        ),
        (
            "{\"word\":2,\"bits\":0,\"step\":1,\"values\":[5]}\n",
            "has no site",
        ),
        ("nothing\n", "holds no values"),
    ] {
        let folder = folder((good.clone() + bad).as_bytes());
        let mut values = Values::open(folder.path()).unwrap().unwrap();
        let error = values.page(0, None, 10, later()).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert!(error.contains(&format!("byte {}", good.len())), "{error}");
    }
    let folder = folder(b"");
    let mut values = Values::open(folder.path()).unwrap().unwrap();
    assert_eq!(values.row_at_word(9).unwrap(), 0);
    let page = values.page(0, None, 10, later()).unwrap();
    assert!(page.rows.is_empty() && page.next.is_none());
    std::fs::remove_file(folder.path().join("values.jsonl")).unwrap();
    assert!(Values::open(folder.path()).unwrap().is_none());
    std::os::unix::fs::symlink("/dev/null", folder.path().join("values.jsonl")).unwrap();
    assert!(Values::open(folder.path()).is_err());
}

fn site(kind: &'static str, sha256: &str, paused_at: u32) -> Site {
    Site {
        site: 0,
        kind,
        sha256: Some(sha256.into()),
        offset: Some(u64::from(paused_at)),
        paused_at: Some(u64::from(paused_at)),
        pauses: 0,
        followed: None,
        problem: None,
        names: Vec::new(),
    }
}

fn at(word: u64, bits: u32, site: u32, pause: u64) -> Row {
    let line = row(word, bits, site, pause, "");
    read_row(&mut line.as_bytes(), 0).unwrap()
}

/// The words that begin a record of this kind.
fn records(words: &[u64], wanted: u8) -> Vec<usize> {
    let (mut at, mut found) = (0, Vec::new());
    while at < words.len() {
        match classify(words[at]) {
            Word::Header(record) => {
                if record.kind == wanted {
                    found.push(at);
                }
                at += 1 + record.count as usize;
            }
            _ => at += 1,
        }
    }
    found
}

/// The places a replay pauses at that stops before each switch of a stream: in
/// the branch word that stands open, if there is one.
pub(crate) fn before_each_switch(words: &[u64]) -> Vec<(u64, u32)> {
    let switches = records(words, kind::JS_SWITCH);
    let before = |at: usize| match classify(words[at - 1]) {
        Word::Branch { bits } => (at as u64 - 1, bits),
        _ => (at as u64, 0),
    };
    switches.into_iter().map(before).collect()
}

fn steps(reader: &StreamReader, sites: &[Site], rows: &mut [Row]) -> Vec<Option<u64>> {
    let looked = reader.steps_of_rows(sites, rows, LONG).unwrap();
    assert_eq!(looked, rows.len());
    rows.iter().map(|row| row.step).collect()
}

/// A row stands where the replay had written its stream to. A record that is no
/// step can follow the pause and stand before the decision: the code of a
/// function V8 compiles at its first call, or a clock.
#[test]
fn a_pause_in_javascript_is_joined_to_the_step_it_stood_before() {
    let mut words = switched();
    let pauses = before_each_switch(&words);
    assert_eq!(pauses.len(), 6);
    // Behind the pause and before the fourth decision.
    let fourth = records(&words, kind::JS_SWITCH)[3];
    words.splice(fourth..fourth, [1 << 63 | 0x39 << 56 | 1 << 48 | 1, 77]);
    let end = words.len() - 2;
    words[end + 1] = end as u64;
    let (_disk, reader) = built(words);
    let found = reader.dispatchers(5, LONG).unwrap().dispatchers;
    let (offset, position) = (found[0].offset, found[0].source_position.unwrap());
    let expected: Vec<_> = all_steps(&reader, Detail::Instruction, 100)
        .into_iter()
        .filter(|item| item.kind == "instruction" && item.offset == Some(offset))
        .map(|item| Some(item.step))
        .collect();
    assert_eq!(expected.len(), 6);

    let script = utf16_sha256(F0);
    let rows: Vec<Row> = (0..)
        .zip(&pauses)
        .map(|(n, (word, bits))| at(word + if n > 3 { 2 } else { 0 }, *bits, 0, n))
        .collect();
    let sites = [site("js", &script, position)];
    assert_eq!(steps(&reader, &sites, &mut rows.clone()), expected);
    // A page can start at any row.
    for first in 1..rows.len() {
        let got = steps(&reader, &sites, &mut rows[first..].to_vec());
        assert_eq!(got, expected[first..], "from row {first}");
    }

    // Another script, another place, and a place in a module find nothing.
    for wrong in [
        site("js", &utf16_sha256(b"other"), position),
        site("js", &script, position + 1),
        site("wasm", &script, position),
    ] {
        assert_eq!(steps(&reader, &[wrong], &mut rows.clone()), [None; 6]);
    }

    // Two places at one word: each row has the step of its own.
    let load = position - 2;
    let two = [site("js", &script, load), sites[0].clone()];
    let mut rows = vec![rows[0].clone(), rows[0].clone(), rows[1].clone()];
    (rows[1].site, rows[2].site) = (1, 1);
    let both = steps(&reader, &two, &mut rows);
    assert_eq!(both[1..], expected[..2]);
    assert_eq!(both[0].unwrap() + 1, expected[0].unwrap());

    // No time: the first rows are told from the ones that were not looked for.
    let looked = reader
        .steps_of_rows(&sites, &mut rows, Duration::ZERO)
        .unwrap();
    assert!(looked < rows.len(), "{looked}");
}

/// Two calls of a loop that takes a `br_table` of five labels three times: one bit
/// for the prologue, then three for the table and one for the loop.
#[test]
fn a_pause_in_wasm_is_joined_to_the_step_it_stood_before() {
    let body = Asm::new()
        .const_(3)
        .lset(0)
        .loop_()
        .block()
        .block()
        .block()
        .lget(0)
        .br_table(&[0, 0, 1, 2], 0)
        .end()
        .nop()
        .end()
        .nop()
        .end()
        .lget(0)
        .const_(1)
        .sub()
        .lset(0)
        .lget(0)
        .br_if(0)
        .end();
    let mut w = World::new();
    let module = w.module(0, &[body], 0);
    let instance = w.instance(module, Vec::new());
    for _ in 0..2 {
        w.call_export(instance, 0).unwrap();
    }
    let words = w.finish().0;
    let rows: Vec<Row> = records(&words, kind::WASM_ENTER)
        .iter()
        .flat_map(|enter| (0..3).map(|turn| (*enter as u64 + 2, 1 + turn * 4)))
        .zip(0..)
        .map(|((word, bits), pause)| at(word, bits, 0, pause))
        .collect();
    assert_eq!(rows.len(), 6);
    let (_disk, reader) = built(words);
    let best = &reader.dispatchers(5, LONG).unwrap().dispatchers[0];
    let module = best.function.module_sha256.clone().unwrap();
    let expected: Vec<_> = all_steps(&reader, Detail::Instruction, 100)
        .into_iter()
        .filter(|item| item.kind == "instruction" && item.offset == Some(best.offset))
        .map(|item| Some(item.step))
        .collect();
    let sites = [site("wasm", &module, best.offset)];
    assert_eq!(steps(&reader, &sites, &mut rows.clone()), expected);
    let other = [site("wasm", &"0".repeat(64), best.offset)];
    assert_eq!(steps(&reader, &other, &mut rows.clone()), [None; 6]);
}
