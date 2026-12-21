//! Case folders written by hand the way V8's cctests write them
//! ([`super::js_folder`] reads such folders): the checker finds each kind of
//! difference it is meant to find, and passes the folder that has none.
use super::{
    js_folder::{CaseReport, check_case, check_folder, light_cases_without_every_input},
    js_ref::{JI::*, encode, func, i, table_json},
    light::light_words,
    reference::{NO_CALLER, World},
};
use crate::recording_stream::source::{CHUNK_HEADER_BYTES, CHUNK_WORDS};
use std::{
    fs,
    path::{Path, PathBuf},
};

const LONE: u64 = 4;
const NO_SOURCE: u64 = 8;

/// Where `mark(n)` stands in a script of `len` units when it is the `k`th of
/// a function that has four fillers after each call: the reference encoder
/// gives the bytecode at ordinal `m` the source position `10 + 2m`, and
/// `TraceEnter` is ordinal 0.
fn mark_position(k: usize) -> usize {
    12 + 10 * k
}

/// The text of a script that has `mark(n)` at each mark's position, after
/// `lead` units of its own.
fn marked_text(lead: &[u16], marks: &[i64]) -> Vec<u16> {
    let mut text: Vec<u16> = lead.to_vec();
    text.resize(mark_position(marks.len()) + 12, b' ' as u16);
    for (k, n) in marks.iter().enumerate() {
        let call: Vec<u16> = format!("mark({n});").encode_utf16().collect();
        let at = mark_position(k);
        text[at..at + call.len()].copy_from_slice(&call);
    }
    text
}

/// The text in the form of the contract: a lone surrogate keeps its
/// three-byte form, and a pair is one four-byte form.
fn wtf8(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < units.len() {
        let unit = units[at] as u32;
        let pair = (0xd800..0xdc00).contains(&unit)
            && units
                .get(at + 1)
                .is_some_and(|low| (0xdc00..0xe000).contains(&(*low as u32)));
        let cp = if pair {
            let low = units[at + 1] as u32;
            at += 1;
            0x1_0000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
        } else {
            unit
        };
        at += 1;
        match cp {
            0..=0x7f => out.push(cp as u8),
            0x80..=0x7ff => out.extend([0xc0 | (cp >> 6) as u8, 0x80 | (cp & 0x3f) as u8]),
            0x800..=0xffff => out.extend([
                0xe0 | (cp >> 12) as u8,
                0x80 | ((cp >> 6) & 0x3f) as u8,
                0x80 | (cp & 0x3f) as u8,
            ]),
            _ => out.extend([
                0xf0 | (cp >> 18) as u8,
                0x80 | ((cp >> 12) & 0x3f) as u8,
                0x80 | ((cp >> 6) & 0x3f) as u8,
                0x80 | (cp & 0x3f) as u8,
            ]),
        }
    }
    out
}

/// The stream of one function that calls `mark(n)` (a call bytecode that runs
/// no JavaScript, so it leaves no word) for each of `marks`, with four
/// fillers after each, and returns.
fn marked_world(text: &[u16], marks: &[i64], flags: u64) -> World {
    let mut ins = Vec::new();
    for _ in marks {
        ins.push(i(CallHost(0)));
        ins.extend((0..4).map(|_| i(Smi(0))));
    }
    ins.push(i(Return));
    let mut w = World::new();
    w.w.blob(1, table_json().as_bytes());
    let code = w.w.blob(2, &encode(&func(ins)).code);
    let bytes = wtf8(text);
    let blob = w.w.blob(4, &bytes);
    w.w.script_record(1, [blob, text.len() as u64, 0, flags]);
    w.w.record(0x10, 0, &[1 | 1 << 32, 100 << 32, code, 0]);
    w.w.record(0x15, 7, &[]);
    w.w.entry(2, 0, NO_CALLER);
    // The return's decision bit.
    w.w.bit(false);
    w
}

fn marked_stream(text: &[u16], marks: &[i64], flags: u64) -> Vec<u64> {
    let mut w = marked_world(text, marks, flags);
    w.w.end(2);
    w.w.finish()
}

/// Writes `words` as the one stream of a case folder, the way the cctests
/// write it: chunk files, and no manifest.
fn write_chunks(case: &Path, words: &[u64]) {
    let dir = case.join("streams/1");
    fs::create_dir_all(&dir).unwrap();
    let parts: Vec<&[u64]> = if words.is_empty() {
        vec![&[]]
    } else {
        words.chunks(CHUNK_WORDS as usize).collect()
    };
    for (n, part) in parts.iter().enumerate() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"REBCHNK1");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&1u64.to_le_bytes());
        bytes.extend_from_slice(&(n as u64).to_le_bytes());
        bytes.extend_from_slice(&((n as u64) * CHUNK_WORDS).to_le_bytes());
        bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
        bytes.resize(CHUNK_HEADER_BYTES as usize, 0);
        for word in *part {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        fs::write(dir.join(format!("{n}.rebr")), bytes).unwrap();
    }
}

fn marks_file(marks: &[i64]) -> String {
    marks.iter().map(|m| format!("{m}\n")).collect()
}

/// A case folder of the form the cctests write, for `marks` called in order.
fn write_case(root: &Path, name: &str, marks: &[i64]) -> PathBuf {
    write_case_listing(root, name, marks, marks)
}

/// As `write_case`, with a `marks.txt` that lists `listed` (what V8's `mark`
/// callback was called with) while the program calls `called`.
fn write_case_listing(root: &Path, name: &str, called: &[i64], listed: &[i64]) -> PathBuf {
    let text = marked_text(&[], called);
    let case = root.join(name);
    write_chunks(&case, &marked_stream(&text, called, 0));
    fs::write(case.join("marks.txt"), marks_file(listed)).unwrap();
    fs::create_dir_all(case.join("scripts")).unwrap();
    fs::write(case.join("scripts/1.js"), wtf8(&text)).unwrap();
    case
}

fn only(root: &Path) -> CaseReport {
    let mut cases = check_folder(root);
    assert_eq!(cases.len(), 1, "{cases:#?}");
    cases.remove(0)
}

fn assert_whole(report: &CaseReport) {
    assert!(report.problems.is_empty(), "{report:#?}");
}

fn assert_problem(report: &CaseReport, what: &str) {
    assert!(
        report.problems.iter().any(|p| p.contains(what)),
        "no problem says {what:?}: {report:#?}"
    );
}

const MARKS: &[i64] = &[3, 7, 7, 12, 0];

#[test]
fn a_folder_written_as_v8_writes_it_is_whole() {
    let root = tempfile::tempdir().unwrap();
    write_case(root.path(), "program", MARKS);
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!(report.marks, MARKS.len());
    assert_eq!((report.scripts, report.compared, report.lossy), (1, 1, 0));
    assert!(report.steps > MARKS.len() as u64 * 5, "{report:#?}");
    // A case folder named alone is a case too, and a folder with two has two.
    assert_whole(&only(&root.path().join("program")));
    write_case(root.path(), "another", &[1, 2]);
    let both = check_folder(root.path());
    assert_eq!(
        both.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["another", "program"]
    );
    assert!(both.iter().all(|c| c.problems.is_empty()), "{both:#?}");
    // A program that calls nothing has an empty marks file.
    let empty = tempfile::tempdir().unwrap();
    write_case(empty.path(), "quiet", &[]);
    assert_eq!(only(empty.path()).marks, 0);
}

#[test]
fn a_request_to_stop_is_no_mark() {
    // `mark(-1)` asks the host to terminate the program and is not recorded in
    // marks.txt, so the replay does not count it either.
    let root = tempfile::tempdir().unwrap();
    write_case_listing(root.path(), "stopped", &[3, -1, 4], &[3, 4]);
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!(report.marks, 2);
}

#[test]
fn only_a_call_bytecode_counts_as_a_mark() {
    // The text has a `mark(99)` where a filler bytecode (not a call) has its
    // position: a reader that counted it would report a mark V8 never made.
    let root = tempfile::tempdir().unwrap();
    let mut text = marked_text(&[], &[3]);
    let extra: Vec<u16> = "mark(99);".encode_utf16().collect();
    text[20..20 + extra.len()].copy_from_slice(&extra);
    let case = root.path().join("filler");
    write_chunks(&case, &marked_stream(&text, &[3], 0));
    fs::write(case.join("marks.txt"), "3\n").unwrap();
    fs::create_dir_all(case.join("scripts")).unwrap();
    fs::write(case.join("scripts/1.js"), wtf8(&text)).unwrap();
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!(report.marks, 1);
}

#[test]
fn a_difference_in_a_script_is_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", MARKS);
    let mut text = fs::read(case.join("scripts/1.js")).unwrap();
    text[40] = b'x';
    fs::write(case.join("scripts/1.js"), &text).unwrap();
    let report = only(root.path());
    assert_problem(
        &report,
        "script 1 (starts at line offset 0, column offset 0): the stream's text and V8's differ: first difference at byte 40",
    );
    // The marks come from the stream's own text, so they still agree.
    assert_eq!(report.problems.len(), 1, "{report:#?}");
    // A file that is only shorter or longer differs too.
    for edit in [text.len() - 1, text.len() + 1] {
        text.resize(edit, b' ');
        fs::write(case.join("scripts/1.js"), &text).unwrap();
        assert_problem(&only(root.path()), "differ");
    }
}

#[test]
fn marks_in_another_order_or_number_are_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", MARKS);
    for (what, file, at) in [
        ("another order", "3\n7\n12\n7\n0\n", 2),
        ("one fewer", "3\n7\n7\n12\n", 4),
        ("one more", "3\n7\n7\n12\n0\n9\n", 5),
        ("another number", "3\n7\n7\n12\n1\n", 4),
        ("none", "", 0),
    ] {
        fs::write(case.join("marks.txt"), file).unwrap();
        let report = only(root.path());
        assert_problem(&report, "mark calls differ");
        assert_problem(&report, &format!("first difference at call {at}"));
        assert_eq!(report.problems.len(), 1, "{what}: {report:#?}");
    }
    fs::write(case.join("marks.txt"), "3\nseven\n").unwrap();
    assert_problem(&only(root.path()), "marks.txt line 2 is not a number");
    fs::remove_file(case.join("marks.txt")).unwrap();
    assert_problem(&only(root.path()), "marks.txt cannot be read");
}

#[test]
fn what_v8_did_not_keep_is_counted_and_not_a_difference() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", MARKS);
    // V8 dropped the script before it wrote its files, and held another that
    // no function of the stream ran from.
    fs::remove_file(case.join("scripts/1.js")).unwrap();
    fs::write(case.join("scripts/9.js"), "var unrelated;").unwrap();
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!(
        (report.compared, report.without_file, report.unseen_files),
        (0, 1, 1)
    );
}

#[test]
fn a_lone_surrogate_may_be_written_by_v8_with_a_replacement() {
    let root = tempfile::tempdir().unwrap();
    // A lone surrogate, then a pair (two units, four bytes), so that a mark's
    // position in units is not its position in bytes.
    let lead = [0xd800u16, 0xd83d, 0xde00, b'a' as u16];
    let text = marked_text(&lead, &[5, 6]);
    let case = root.path().join("surrogates");
    write_chunks(&case, &marked_stream(&text, &[5, 6], LONE));
    fs::write(case.join("marks.txt"), marks_file(&[5, 6])).unwrap();
    fs::create_dir_all(case.join("scripts")).unwrap();
    // The text exactly as the stream holds it.
    fs::write(case.join("scripts/1.js"), wtf8(&text)).unwrap();
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!((report.compared, report.lossy, report.marks), (1, 0, 2));
    // The text with the surrogate replaced, as a UTF-8 string holds it.
    let lossy: String = char::decode_utf16(text.iter().copied())
        .map(|u| u.unwrap_or('\u{fffd}'))
        .collect();
    fs::write(case.join("scripts/1.js"), lossy.as_bytes()).unwrap();
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!((report.compared, report.lossy), (1, 1));
    // Any other difference is still one.
    let other = lossy.replace('a', "b");
    fs::write(case.join("scripts/1.js"), other.as_bytes()).unwrap();
    assert_problem(&only(root.path()), "differ");
    // And a script without a lone surrogate gets no such allowance.
    let plain = root.path().join("plain");
    let text = marked_text(&[], &[5]);
    write_chunks(&plain, &marked_stream(&text, &[5], 0));
    fs::write(plain.join("marks.txt"), "5\n").unwrap();
    fs::create_dir_all(plain.join("scripts")).unwrap();
    fs::write(plain.join("scripts/1.js"), "\u{fffd}".repeat(2)).unwrap();
    let report = check_case(&plain);
    assert_problem(&report, "differ");
}

#[test]
fn a_script_that_has_no_source_but_has_a_file_is_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", &[4]);
    // The stream also holds a second script that has no source.
    let text = marked_text(&[], &[4]);
    let mut w = marked_world(&text, &[4], 0);
    w.w.script_record(2, [0, 0, 0, NO_SOURCE]);
    w.w.end(2);
    write_chunks(&case, &w.w.finish());
    // V8 has no file for it: nothing to compare, nothing wrong.
    let report = only(root.path());
    assert_whole(&report);
    assert_eq!(
        (report.scripts, report.compared, report.without_file),
        (2, 1, 1)
    );
    // V8 has the text after all: the stream said it did not.
    fs::write(case.join("scripts/2.js"), "var late;").unwrap();
    assert_problem(
        &only(root.path()),
        "script 2 is written as having no source, and V8 still has it",
    );
}

#[test]
fn a_stream_that_stops_short_is_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", MARKS);
    let text = marked_text(&[], MARKS);
    let words = marked_stream(&text, MARKS, 0);
    // Without its `stream_end` (a header and its own index).
    write_chunks(&case, &words[..words.len() - 2]);
    let report = only(root.path());
    assert_problem(&report, "holds no stream_end");
    // Cut inside the last record.
    write_chunks(&case, &words[..words.len() - 1]);
    let report = only(root.path());
    assert_problem(&report, "ends inside the record");
    // A stream of no words at all.
    write_chunks(&case, &[]);
    let report = only(root.path());
    assert!(!report.problems.is_empty(), "{report:#?}");
}

#[test]
fn a_stream_that_says_it_is_uncovered_is_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", &[1]);
    let text = marked_text(&[], &[1]);
    let mut w = marked_world(&text, &[1], 0);
    w.w.record(0x16, 3, &[]);
    w.w.end(2);
    write_chunks(&case, &w.w.finish());
    let report = only(root.path());
    assert_problem(&report, "js_uncovered (reason 3)");
}

#[test]
fn a_chunk_that_is_not_the_contracts_is_found() {
    let root = tempfile::tempdir().unwrap();
    let case = write_case(root.path(), "program", MARKS);
    let chunk = case.join("streams/1/0.rebr");
    let good = fs::read(&chunk).unwrap();
    for (what, at, byte) in [
        ("is damaged", 0, b'X'),
        ("is damaged", 8, 2),
        ("says it belongs to stream 2", 16, 2),
    ] {
        let mut bad = good.clone();
        bad[at] = byte;
        fs::write(&chunk, &bad).unwrap();
        assert_problem(&only(root.path()), what);
    }
    // A chunk the recorder never closed names no word count.
    let mut open = good.clone();
    open[40..48].fill(0);
    fs::write(&chunk, &open).unwrap();
    assert_problem(&only(root.path()), "still says it is being written");
    // A chunk file that is named for itself and leaves a gap before it.
    fs::write(&chunk, &good).unwrap();
    let mut later = good.clone();
    later[24..32].copy_from_slice(&2u64.to_le_bytes());
    later[32..40].copy_from_slice(&(2 * CHUNK_WORDS).to_le_bytes());
    fs::write(case.join("streams/1/2.rebr"), &later).unwrap();
    assert_problem(&only(root.path()), "chunk 2 starts at word");
    // A file that is no chunk of the stream's.
    fs::write(case.join("streams/1/2.rebr"), &good).unwrap();
    assert_problem(&only(root.path()), "chunk 2 is damaged");
}

#[test]
fn a_folder_with_no_case_is_no_case() {
    let root = tempfile::tempdir().unwrap();
    assert!(check_folder(root.path()).is_empty());
    fs::create_dir_all(root.path().join("empty/streams")).unwrap();
    let report = only(root.path());
    assert_problem(&report, "the case holds no stream");
}

/// A light case is judged by what a light stream says of itself, and one that
/// is not what it says is a problem, not a case with no marks.
#[test]
fn a_light_case_is_read_whole_and_a_broken_one_is_not_passed_over() {
    let root = tempfile::tempdir().unwrap();
    let light = |name: &str, words: &[u64]| {
        let case = root.path().join(name);
        write_chunks(&case, words);
        fs::write(case.join("marks.txt"), "").unwrap();
        check_case(&case)
    };
    let good = light("good", &light_words(&[]));
    assert!(good.problems.is_empty(), "{:?}", good.problems);
    assert_eq!((good.light, good.light_held, good.steps), (1, 1, 0));
    let marked = light("marked", &light_words(&[3]));
    assert!(marked.problems.is_empty(), "{:?}", marked.problems);
    assert_eq!((marked.light, marked.light_held), (1, 0));
    // V8's own cases may lose no input, but for the one that is known to.
    let known = light("host-inputs-Light-paths-1", &light_words(&[3]));
    assert_eq!(
        light_cases_without_every_input(&[good, marked, known]),
        ["marked"]
    );
    let mut words = light_words(&[]);
    words[4] = 6;
    assert!(!light("claims Wasm", &words).problems.is_empty());
    let mut words = light_words(&[]);
    let last = words.len() - 2;
    words.insert(last, 0b10);
    assert!(!light("holds a step", &words).problems.is_empty());
}

#[test]
fn the_javascript_streams_v8_dumped_match_their_scripts_and_marks() {
    let Some(dir) = std::env::var_os("REB_JS_STREAM_DIR").filter(|d| !d.is_empty()) else {
        eprintln!("REB_JS_STREAM_DIR is not set: no dumped JavaScript stream to read");
        return;
    };
    let dir = Path::new(&dir);
    let cases = check_folder(dir);
    assert!(
        !cases.is_empty(),
        "no case (a folder with streams/) in {}",
        dir.display()
    );
    let mut failures = Vec::new();
    for case in &cases {
        eprintln!("{}", case.summary());
        for problem in &case.problems {
            failures.push(format!("{}: {problem}", case.name));
        }
    }
    for name in light_cases_without_every_input(&cases) {
        failures.push(format!("{name}: a light stream that lost an input"));
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
