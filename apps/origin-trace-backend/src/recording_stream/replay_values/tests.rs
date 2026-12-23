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

/// The first line for two places in one script and one in a module.
fn head() -> String {
    let place = |at: u32, language: &str, names: Value, told: Value| {
        let mut place = json!({"site": at, "language": language, "sha256": "aa", "names": names,
            "follow": false, "copies": 1, "asked": 90, "left_out": 0});
        place
            .as_object_mut()
            .unwrap()
            .extend(told.as_object().unwrap().clone());
        place
    };
    let half = json!({"is": "string", "utf16": [0xd800]});
    let line = json!({"schema": SCHEMA, "verdict": "left", "sites": [
        place(0, "javascript", json!(["pc", half]),
            json!({"found": true, "offset": 88, "states": 3, "problem": ""})),
        place(1, "javascript", json!(["x"]),
            json!({"found": false, "offset": -1, "states": 0, "problem": "no such place"})),
        place(2, "wasm", json!(["bookmark", "opcode", "local 3"]),
            json!({"found": true, "offset": 129, "states": 1, "problem": ""})),
    ]});
    format!("{line}\n")
}

/// The folder of a replay with these lines behind the first.
fn folder(rows: &[u8]) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let whole = [head().as_bytes(), rows].concat();
    std::fs::write(folder.path().join(FILE), whole).unwrap();
    folder
}

fn open(folder: &tempfile::TempDir) -> Values {
    match Values::open(folder.path()).unwrap() {
        Found::Values(values) => values,
        Found::Nothing => panic!("no file"),
        Found::OtherForm => panic!("another form"),
    }
}

/// A line as `tools/replay_values.py` writes it.
fn row(word: u64, bits: u32, site: u32, state: u64, values: &str) -> String {
    format!(
        "{{\"site\": {site}, \"step\": {state}, \"word\": {word}, \"bits\": {bits}, \"agreed\": {}, \"values\": [{values}]}}\n",
        word < 40
    )
}

fn four() -> String {
    [
        row(
            10,
            3,
            0,
            0,
            r#"1, [1, "], \"values\": [", {"is": "undefined"}]"#,
        ),
        row(10, 9, 2, 1, "4, 17, 1e+22"),
        row(25, 0, 0, 3, r#"{"is": "number", "value": "NaN"}, null"#),
        row(40, 1, 0, 4, "0.1, true"),
    ]
    .concat()
}

const CUT: &str = "{\"cut\": \"the disk is \\\"full\\\"\", \"states\": 4}\n";

fn places(rows: &[Row]) -> Vec<(u32, u64)> {
    rows.iter().map(|row| (row.site, row.state)).collect()
}

#[test]
fn a_row_is_handed_on_as_the_json_it_is() {
    for (cut, why) in [("", None), (CUT, Some("the disk is \"full\""))] {
        let folder = folder((four() + cut).as_bytes());
        let mut values = open(&folder);
        assert_eq!((values.rows, values.cut.as_deref()), (Some(4), why));
        let [first, second, third] = &values.sites[..] else {
            panic!("{:?}", values.sites);
        };
        assert_eq!(
            (first.language, first.names.len()),
            (Language::JavaScript, 2)
        );
        assert_eq!((first.asked, first.offset), (Some(90), Some(88)));
        assert_eq!((second.found, second.states), (Some(false), Some(0)));
        assert_eq!(second.problem, Some(json!("no such place")));
        assert_eq!(third.language, Language::Wasm);
        assert_eq!(third.names, ["bookmark", "opcode", "local 3"]);

        let page = values.page(values.first, None, 10, later()).unwrap();
        assert_eq!(page.next, None);
        assert_eq!(places(&page.rows), [(0, 0), (2, 1), (0, 3), (0, 4)]);
        let agreed: Vec<_> = page.rows.iter().map(|row| row.agreed).collect();
        assert_eq!(agreed, [true, true, true, false]);
        let read: Vec<_> = page.rows.into_iter().map(|r| r.values.unwrap()).collect();
        assert_eq!(
            read,
            [
                vec![
                    json!(1),
                    json!([1, "], \"values\": [", {"is": "undefined"}])
                ],
                vec![json!(4), json!(17), json!(1e22)],
                vec![json!({"is": "number", "value": "NaN"}), Value::Null],
                vec![json!(0.1), json!(true)],
            ]
        );
    }
}

/// What a replay that was stopped did not say is not made up.
#[test]
fn a_place_the_replay_said_nothing_of_is_told_as_that() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(FILE);
    let line = |place: &str| {
        format!(
            "{{\"schema\": \"{SCHEMA}\", \"verdict\": null, \"sites\": [{{\"site\": 0, \"language\": \"wasm\", \"sha256\": \"aa\", \"names\": [], {place}}}]}}\n"
        )
    };
    let silent = r#""follow": false, "found": null, "copies": null, "asked": null, "offset": null, "states": null, "left_out": null, "problem": null"#;
    std::fs::write(&file, line(silent)).unwrap();
    let values = open(&folder);
    assert_eq!((values.sites[0].found, values.rows), (None, None));
    assert_eq!(values.first, values.end);

    // One that says it is of this form has to be.
    for wrong in [
        silent.replace("\"states\": null", "\"states\": \"3\""),
        silent.replace("\"follow\": false, ", ""),
    ] {
        std::fs::write(&file, line(&wrong)).unwrap();
        let error = Values::open(folder.path()).err().unwrap().to_string();
        assert!(error.contains("its first line"), "{error}");
    }
    let twice = line(silent).replace("\"site\": 0", "\"site\": 1");
    std::fs::write(&file, twice).unwrap();
    assert!(Values::open(folder.path()).is_err());
}

#[test]
fn a_file_of_another_form_is_told_from_a_damaged_one() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join(FILE);
    for other in [
        "{\"word\":10,\"bits\":3,\"site\":0,\"step\":0,\"values\":[1,undefined]}\n",
        "{\"schema\": \"reb-replayed-values-v2\", \"sites\": 5}\n",
        "",
    ] {
        std::fs::write(&file, other).unwrap();
        let found = Values::open(folder.path()).unwrap();
        assert!(matches!(found, Found::OtherForm), "{other}");
    }
    std::fs::remove_file(&file).unwrap();
    assert!(matches!(
        Values::open(folder.path()).unwrap(),
        Found::Nothing
    ));
    std::os::unix::fs::symlink("/dev/null", &file).unwrap();
    assert!(Values::open(folder.path()).is_err());
}

#[test]
fn pages_follow_each_other_and_a_word_is_found() {
    for cut in ["", CUT] {
        let folder = folder((four() + cut).as_bytes());
        let mut values = open(&folder);
        let start = values.first;
        for site in [None, Some(0), Some(1), Some(2)] {
            let whole = values.page(start, site, 10, later()).unwrap().rows;
            for (limit, deadline) in [(1, later()), (10, Instant::now())] {
                let (mut from, mut read) = (Some(start), Vec::new());
                while let Some(at) = from {
                    assert!(values.is_a_start(at).unwrap());
                    assert!(!values.is_a_start(at - 1).unwrap());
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
            let expected = values.page(start, None, 10, later()).unwrap().rows[first].clone();
            assert_eq!(page.rows, [expected], "from word {word}");
        }
        let end = values.row_at_word(41).unwrap();
        let page = values.page(end, None, 1, later()).unwrap();
        assert!(page.rows.is_empty() && page.next.is_none());
        assert!(values.is_a_start(end).unwrap() && !values.is_a_start(end + 1).unwrap());
        assert!(!values.is_a_start(0).unwrap());
    }
}

/// One row is as large as what the page held. Above the limit the answer has
/// its place and its size, and goes on with the row behind it.
#[test]
fn a_row_too_large_to_hand_on_says_its_size() {
    let long = format!("\"{}\"", "x".repeat(MOST_ROW as usize));
    let folder = folder((row(1, 0, 0, 0, &long) + &row(2, 0, 0, 1, "5") + CUT).as_bytes());
    let mut values = open(&folder);
    let page = values.page(values.first, None, 10, later()).unwrap();
    assert_eq!(
        page.rows.len(),
        1,
        "a page ends behind the row that fills it"
    );
    assert_eq!((page.rows[0].word, page.rows[0].agreed), (1, true));
    assert_eq!(page.rows[0].values, None);
    // The values, and the `]}` and line end behind them.
    assert_eq!(page.rows[0].values_bytes, Some(long.len() as u64 + 3));
    let next = values.page(page.next.unwrap(), None, 10, later()).unwrap();
    assert_eq!(places(&next.rows), [(0, 1)]);
}

/// The writer opens no more than 30 objects inside each other. In a map of maps
/// each is three levels of JSON.
#[test]
fn the_deepest_value_the_replay_writes_is_read() {
    let mut value = json!({"is": "Map", "deeper": true});
    for _ in 0..30 {
        value = json!({"is": "Map", "entries": [["k", value]]});
    }
    let folder = folder(row(1, 0, 0, 0, &value.to_string()).as_bytes());
    let mut values = open(&folder);
    let page = values.page(values.first, None, 1, later()).unwrap();
    assert_eq!(page.rows[0].values.as_deref(), Some(&[value][..]));
}

#[test]
fn a_damaged_file_is_refused_with_the_place() {
    let good = row(1, 0, 0, 0, "5");
    let bad = row(2, 0, 0, 1, "5");
    for (bad, why) in [
        (bad[..bad.len() - 3].to_owned(), "does not end"),
        (bad.replace("5]", "5"), "is no row"),
        (bad.replace("5]", "NaN]"), "is no row"),
        (bad.replace("\"site\": 0, ", ""), "missing field `site`"),
        (bad.replace(", \"values\": [5]", ""), "holds no values"),
        ("nothing\n".into(), "is no row"),
    ] {
        let folder = folder((good.clone() + &bad).as_bytes());
        let mut values = open(&folder);
        let error = values.page(values.first, None, 10, later()).unwrap_err();
        let error = error.to_string();
        assert!(error.contains(why), "{error}");
        let at = head().len() + good.len();
        assert!(error.contains(&format!("byte {at} ")), "{error}");
    }
    // A last line that is cut itself, and a file that holds no row.
    let broken = folder((good + "{\"cut\": 5}\n").as_bytes());
    let error = Values::open(broken.path()).err().unwrap().to_string();
    assert!(error.contains("its last line"), "{error}");
    for (rows, count) in [("", 4), ("{\"cut\": \"why\", \"states\": 0}\n", 0)] {
        let folder = folder(rows.as_bytes());
        let mut values = open(&folder);
        assert_eq!(values.rows, Some(count));
        let at = values.row_at_word(9).unwrap();
        assert_eq!(at, values.first);
        let page = values.page(at, None, 10, later()).unwrap();
        assert!(page.rows.is_empty() && page.next.is_none());
    }
}

fn site(language: Language, sha256: &str, offset: u32) -> Site {
    Site {
        site: 0,
        language,
        sha256: sha256.into(),
        names: Vec::new(),
        follow: false,
        found: Some(true),
        copies: Some(1),
        asked: Some(i64::from(offset)),
        offset: Some(i64::from(offset)),
        states: Some(0),
        left_out: Some(0),
        problem: None,
    }
}

fn at(word: u64, bits: u32, site: u32, state: u64) -> Row {
    let line = row(word, bits, site, state, "");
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
    let sites = [site(Language::JavaScript, &script, position)];
    assert_eq!(steps(&reader, &sites, &mut rows.clone()), expected);
    // A page can start at any row.
    for first in 1..rows.len() {
        let got = steps(&reader, &sites, &mut rows[first..].to_vec());
        assert_eq!(got, expected[first..], "from row {first}");
    }

    // Another script, another place, and a place in a module find nothing.
    for wrong in [
        site(Language::JavaScript, &utf16_sha256(b"other"), position),
        site(Language::JavaScript, &script, position + 1),
        site(Language::Wasm, &script, position),
        Site {
            found: Some(false),
            ..sites[0].clone()
        },
        Site {
            offset: None,
            ..sites[0].clone()
        },
    ] {
        assert_eq!(steps(&reader, &[wrong], &mut rows.clone()), [None; 6]);
    }

    // Two places at one word: each row has the step of its own.
    let load = position - 2;
    let two = [site(Language::JavaScript, &script, load), sites[0].clone()];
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
    let sites = [site(Language::Wasm, &module, best.offset)];
    assert_eq!(steps(&reader, &sites, &mut rows.clone()), expected);
    let other = [site(Language::Wasm, &"0".repeat(64), best.offset)];
    assert_eq!(steps(&reader, &other, &mut rows.clone()), [None; 6]);
}
