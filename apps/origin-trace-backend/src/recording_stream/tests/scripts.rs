//! `js_script` (kind 0x17): where the source text of each script is. Once per
//! script and stream, before the first `js_function` that names it (script ID
//! 0 is no script); the blob is `source_text` whose UTF-16 length is the
//! record's second word; flag 8 says V8 had no source, with blob 0 and length
//! 0; flag 4 says a lone surrogate stands in the text.
use super::{
    files::{Disk, StreamSpec},
    js_ref::{JI::*, encode, func, i, table_json},
    reader::{open, origin_word, scripted_at},
    reference::{NO_CALLER, World},
};
use crate::recording_stream::{build::BuildReport, error::Reason, verify::Verdict, walk::FuncKey};
use sha2::{Digest, Sha256};

const LONE: u64 = 4;
const NO_SOURCE: u64 = 8;

/// A stream that holds the bytecode table and the code of one function, and
/// the number of that code's blob.
fn base() -> (World, u64) {
    let mut w = World::new();
    w.w.blob(1, table_json().as_bytes());
    let code =
        w.w.blob(2, &encode(&func(vec![i(Smi(1)), i(Return)])).code)
            .to_owned();
    (w, code)
}

fn function(w: &mut World, number: u64, script: u64, code: u64) {
    w.w.record(0x10, number, &[script | 1 << 32, 100 << 32, code, 0]);
}

fn finish(mut w: World) -> Vec<u64> {
    w.w.end(2);
    w.w.finish()
}

fn read(words: Vec<u64>) -> (Verdict, BuildReport) {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    let report = reader.build(None).unwrap();
    (reader.verdict(None).unwrap(), report)
}

/// The reason and word of the decoder's error, and its message.
fn refused(words: Vec<u64>) -> (Reason, u64, String) {
    let (_, report) = read(words);
    let Some(error) = report.error else {
        panic!("the stream decoded to word {}", report.words_read);
    };
    (
        error.reason,
        error.pos.map_or(u64::MAX, |p| p.word),
        error.message,
    )
}

fn whole(words: Vec<u64>) -> Verdict {
    let (v, report) = read(words);
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(v.whole, "{v:#?}");
    v
}

/// The bytes of a text in the form of the contract, with its UTF-16 length
/// counted by hand, and whether a surrogate stands alone in it.
fn texts() -> Vec<(&'static str, Vec<u8>, u64, bool)> {
    vec![
        ("empty", vec![], 0, false),
        ("ascii", b"var a = 1;".to_vec(), 10, false),
        ("with a nul", b"a\0b".to_vec(), 3, false),
        ("two bytes", "é".as_bytes().to_vec(), 1, false),
        ("three bytes", "€".as_bytes().to_vec(), 1, false),
        ("four bytes, a pair", "😀".as_bytes().to_vec(), 2, false),
        ("a lone high surrogate", vec![0xed, 0xa0, 0x80], 1, true),
        ("a lone low surrogate", vec![0xed, 0xb0, 0x80], 1, true),
        (
            "a low then a high",
            vec![0xed, 0xb0, 0x80, 0xed, 0xa0, 0x80],
            2,
            true,
        ),
        (
            "all of them",
            [
                b"a".as_slice(),
                "é€😀".as_bytes(),
                &[0xed, 0xa0, 0x80],
                b"z",
            ]
            .concat(),
            1 + 1 + 1 + 2 + 1 + 1,
            true,
        ),
    ]
}

/// The stream, and the word of its `js_script` record (script 1), with the
/// flags the record gets.
fn stream_flags(bytes: &[u8], units: u64, flags: u64) -> (Vec<u64>, u64) {
    let (mut w, code) = base();
    let blob = w.w.blob(4, bytes);
    let at = w.w.next_index();
    w.w.script_record(1, [blob, units, 0, flags]);
    function(&mut w, 0, 1, code);
    (finish(w), at)
}

fn stream_at(bytes: &[u8], units: u64, lone: bool) -> (Vec<u64>, u64) {
    stream_flags(bytes, units, if lone { LONE } else { 0 })
}

#[test]
fn a_script_whose_text_is_in_every_form_is_whole() {
    for (name, bytes, units, lone) in texts() {
        let v = whole(stream_at(&bytes, units, lone).0);
        assert!(v.coverage.as_ref().unwrap().javascript, "{name}");
    }
    // Eval, module and Function-constructor scripts carry their own flags.
    for flags in [1, 2, 16, 1 | 2 | 16] {
        whole(stream_flags(b"x", 1, flags).0);
    }
}

#[test]
fn a_length_that_is_not_the_blobs_is_refused_at_the_record() {
    for (name, bytes, units, lone) in texts() {
        for wrong in [units + 1, units.wrapping_sub(1), units * 2 + 3] {
            if wrong == units {
                continue;
            }
            let (words, at) = stream_at(&bytes, wrong, lone);
            let (reason, word, message) = refused(words);
            assert_eq!(reason, Reason::Inconsistent, "{name} {wrong}: {message}");
            assert!(message.contains("UTF-16 units"), "{name}: {message}");
            // The record that says the length is where it is found.
            assert_eq!(word, at, "{name}");
        }
    }
}

#[test]
fn the_lone_surrogate_flag_says_what_the_bytes_hold() {
    for (name, bytes, units, lone) in texts() {
        // The flag the other way round is a lie about the text.
        let (words, at) = stream_at(&bytes, units, !lone);
        let (reason, word, message) = refused(words);
        assert_eq!(reason, Reason::Inconsistent, "{name}: {message}");
        assert!(message.contains("lone surrogate"), "{name}: {message}");
        assert_eq!(word, at, "{name}");
    }
}

#[test]
fn text_that_is_not_the_form_of_the_contract_is_refused() {
    let cases: [(&str, Vec<u8>); 9] = [
        (
            "a surrogate pair as two three-byte forms",
            vec![0xed, 0xa0, 0x80, 0xed, 0xb0, 0x80],
        ),
        ("an overlong two-byte form", vec![0xc0, 0x80]),
        ("an overlong three-byte form", vec![0xe0, 0x80, 0x80]),
        ("past the last code point", vec![0xf4, 0x90, 0x80, 0x80]),
        ("a cut sequence at the end", vec![b'a', 0xe2, 0x82]),
        ("a continuation that does not", vec![0xe2, 0x41, 0x41]),
        ("a continuation byte alone", vec![0x80]),
        ("a byte that is no UTF-8", vec![0xff]),
        ("a five-byte lead", vec![0xf8, 0x88, 0x80, 0x80, 0x80]),
    ];
    for (name, bytes) in cases {
        let (words, _) = stream_flags(&bytes, bytes.len() as u64, 0);
        let (reason, _, message) = refused(words);
        assert_eq!(reason, Reason::BadBlob, "{name}: {message}");
        assert!(message.contains("source text blob"), "{name}: {message}");
    }
}

#[test]
fn a_function_whose_script_has_no_js_script_is_refused() {
    let (mut w, code) = base();
    function(&mut w, 0, 7, code);
    let (reason, word, message) = refused(finish(w));
    assert_eq!(reason, Reason::Undefined);
    assert!(message.contains("script 7"), "{message}");
    assert!(message.contains("js_script"), "{message}");
    assert!(word > 0);

    // A script that comes after the function that names it is too late.
    let (mut w, code) = base();
    function(&mut w, 0, 3, code);
    w.w.script(3, "x", None, 0);
    assert_eq!(refused(finish(w)).0, Reason::Undefined);

    // Another script's ID is no help.
    let (mut w, code) = base();
    w.w.script(1, "x", None, 0);
    function(&mut w, 0, 2, code);
    assert_eq!(refused(finish(w)).0, Reason::Undefined);

    // Script ID 0 is no script: its functions need no js_script.
    let (mut w, code) = base();
    function(&mut w, 0, 0, code);
    whole(finish(w));
}

#[test]
fn a_script_stored_twice_is_refused() {
    let (mut w, _) = base();
    w.w.script(3, "a", None, 0);
    w.w.script(3, "b", None, 0);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::Inconsistent);
    assert!(message.contains("stored twice"), "{message}");
}

#[test]
fn a_script_names_text_that_is_there_and_is_text() {
    // A blob that was never stored.
    let (mut w, _) = base();
    w.w.script_record(1, [99, 0, 0, 0]);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::Undefined);
    assert!(message.contains("not stored"), "{message}");
    // A blob of another kind: the function code.
    let (mut w, code) = base();
    w.w.script_record(1, [code, 1, 0, 0]);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::Undefined);
    assert!(message.contains("not source text"), "{message}");
    // A name that is no text.
    let (mut w, code) = base();
    let text = w.w.blob(4, b"x");
    w.w.script_record(1, [text, 1, code, 0]);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::Undefined);
    assert!(message.contains("name"), "{message}");
    // A name that was never stored.
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    w.w.script_record(1, [text, 1, 50, 0]);
    assert_eq!(refused(finish(w)).0, Reason::Undefined);
    // The source and the name are blobs of their own, not one blob.
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    w.w.script_record(1, [text, 1, text, 0]);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::Inconsistent);
    assert!(message.contains("one blob"), "{message}");
    // A script ID that is not 32 bits, and a record of the wrong size.
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    w.w.record(0x17, 1 << 40, &[text, 1, 0, 0]);
    assert_eq!(refused(finish(w)).0, Reason::BadWord);
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    w.w.record(0x17, 1, &[text, 1, 0]);
    assert_eq!(refused(finish(w)).0, Reason::BadWord);
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    // (Five words are the record with its origin; six are too many.)
    w.w.record(0x17, 1, &[text, 1, 0, 0, 0, 0]);
    assert_eq!(refused(finish(w)).0, Reason::BadWord);
}

#[test]
fn a_script_without_source_is_not_whole_in_its_javascript() {
    let (mut w, code) = base();
    w.w.script(1, "kept", None, 0);
    function(&mut w, 0, 1, code);
    let at = w.w.next_index();
    // V8 had no source for script 2: flag 8, with blob 0 and length 0.
    w.w.script_record(2, [0, 0, 0, NO_SOURCE | 1]);
    function(&mut w, 1, 2, code);
    let (v, report) = read(finish(w));
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(!v.whole, "{v:#?}");
    let three = v.conditions.iter().find(|c| c.number == 3).unwrap();
    assert_eq!(three.state, "fail", "{three:?}");
    assert_eq!(three.word, Some(at));
    let message = three.message.as_ref().unwrap();
    assert!(
        message.contains("script 2") && message.contains("no source text"),
        "{message}"
    );
    assert!(!v.coverage.as_ref().unwrap().javascript);
    assert_eq!(
        report.no_text.map(|n| (n.0, n.1, n.2)),
        Some((at, 2, NO_SOURCE | 1))
    );
    // With two such scripts, the first is the one named.
    let (mut w, code) = base();
    let first = w.w.next_index();
    w.w.script_record(1, [0, 0, 0, NO_SOURCE | 16]);
    function(&mut w, 0, 1, code);
    w.w.script_record(2, [0, 0, 0, NO_SOURCE]);
    let (_, report) = read(finish(w));
    assert_eq!(
        report.no_text.map(|n| (n.0, n.1, n.2)),
        Some((first, 1, NO_SOURCE | 16))
    );
}

#[test]
fn the_flags_of_a_script_say_what_its_record_holds() {
    // An empty source is a blob of no bytes, never blob 0 with no flag 8.
    let (mut w, _) = base();
    w.w.script_record(1, [0, 0, 0, 0]);
    let (reason, _, message) = refused(finish(w));
    assert_eq!(reason, Reason::BadWord);
    assert!(message.contains("flag 8"), "{message}");
    let (mut w, _) = base();
    w.w.script_record(1, [0, 0, 0, 1]);
    assert_eq!(refused(finish(w)).0, Reason::BadWord);
    // With flag 8 the source blob, the length and a lone surrogate are none.
    let (mut w, _) = base();
    let text = w.w.blob(4, b"x");
    w.w.script_record(1, [text, 0, 0, NO_SOURCE]);
    assert_eq!(refused(finish(w)).0, Reason::Inconsistent);
    let (mut w, _) = base();
    w.w.script_record(1, [0, 5, 0, NO_SOURCE]);
    assert_eq!(refused(finish(w)).0, Reason::Inconsistent);
    let (mut w, _) = base();
    w.w.script_record(1, [0, 0, 0, NO_SOURCE | LONE]);
    assert_eq!(refused(finish(w)).0, Reason::Inconsistent);
    // A flag later than this reader knows: read, and shown as not understood.
    let (words, at) = stream_flags(b"x", 1, 32 | 1);
    let (v, report) = read(words);
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(!v.whole, "{v:#?}");
    assert_eq!(report.first_skipped, Some((at, 0x17, Some(5))));
    assert_eq!(v.unknown_records, 1);
    let five = v.conditions.iter().find(|c| c.number == 5).unwrap();
    assert_eq!(five.state, "fail", "{five:?}");
}

/// What the function read says of where the text is, from a recording that
/// ran two functions of two scripts.
#[test]
fn a_function_says_where_the_text_of_its_script_is() {
    let mut w = World::new();
    let text0 = "function f0(a) { return a + 0; }";
    let fns = w.define_js(vec![
        func(vec![i(Ldar(0)), i(Return)]),
        func(vec![i(Ldar(0)), i(Return)]),
    ]);
    for f in &fns {
        let _ = w.js_call(*f, 2, NO_CALLER, 5);
    }
    let words = finish(w);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    reader.build(None).unwrap();
    let rows = reader.functions(Some(false), None, None, 10).unwrap();
    assert_eq!(rows.len(), 2);
    let (row, _, _) = &rows[0];
    let location = row.text_location.as_ref().expect("a location");
    assert_eq!(location.script_id, 1);
    assert!(!location.missing);
    let blob = location.blob.expect("a blob");
    assert_eq!(
        location.sha256.as_deref(),
        Some(hex(&Sha256::digest(text0)).as_str())
    );
    assert_eq!(location.utf16_units, text0.encode_utf16().count() as u64);
    assert!(location.name_blob.is_some() && location.name_blob != Some(blob));
    assert!(location.name_sha256.is_some());
    // The summary of one function says it too; a step does not.
    let summary = reader
        .function_summary(
            FuncKey {
                wasm: false,
                id: 1,
                func: 0,
            },
            10,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        summary.function.text_location.as_ref().unwrap().script_id,
        2
    );
    let page = reader
        .steps(
            crate::recording_stream::reader::Place::Step(0),
            0,
            crate::recording_stream::query::Detail::Call,
            10,
            std::time::Duration::from_secs(5),
        )
        .unwrap();
    assert!(
        page.items
            .iter()
            .all(|item| item.function.text_location.is_none())
    );
    // The serialised form never names the text itself.
    let json = serde_json::to_string(&summary).unwrap();
    assert!(!json.contains("function f1"), "{json}");
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The scripts are part of what the index stores: another reader of the same
/// folder answers the same without reading the stream's definitions again.
#[test]
fn the_index_keeps_the_scripts() {
    let mut w = World::new();
    let fns = w.define_js(vec![func(vec![i(Ldar(0)), i(Return)])]);
    let _ = w.js_call(fns[0], 2, NO_CALLER, 5);
    w.w.script_record(9, [0, 0, 0, NO_SOURCE]);
    let words = finish(w);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let first = open(&disk, 1);
    first.build(None).unwrap();
    let before = first.verdict(None).unwrap();
    assert!(!before.whole);
    let again = open(&disk, 1);
    let verdict = again.verdict(None).unwrap();
    assert_eq!(
        verdict
            .conditions
            .iter()
            .map(|c| (c.state, c.word))
            .collect::<Vec<_>>(),
        before
            .conditions
            .iter()
            .map(|c| (c.state, c.word))
            .collect::<Vec<_>>()
    );
    let rows = again.functions(Some(false), None, None, 10).unwrap();
    assert_eq!(rows[0].0.text_location.as_ref().unwrap().script_id, 1);
    let registry = again.registry().unwrap();
    assert_eq!(registry.scripts.len(), 2);
    assert_eq!(registry.script(9).map(|s| s.flags), Some(NO_SOURCE));
    let one = registry.script(1).unwrap();
    assert_eq!(
        Some(one.units),
        registry.blob(one.blob).unwrap().units,
        "the blob's length is what the index holds"
    );
    assert!(!registry.blob(one.blob).unwrap().lone_surrogate);
}

/// The text locations the function read gives for the two functions of
/// `scripted_at`, as the answer would show them.
fn locations(words: Vec<u64>) -> Vec<serde_json::Value> {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    reader.build(None).unwrap();
    let rows = reader.functions(Some(false), None, None, 10).unwrap();
    rows.iter()
        .map(|(row, _, _)| serde_json::to_value(row.text_location.as_ref().unwrap()).unwrap())
        .collect()
}

#[test]
fn the_fifth_word_holds_the_line_offset_low_and_the_column_offset_high() {
    // Each half is a 32-bit two's complement number. The reader's own halves
    // are checked against literal words, not against the test writer's.
    use crate::recording_stream::registry::ScriptOrigin;
    let at = |line_offset, column_offset| ScriptOrigin {
        line_offset,
        column_offset,
    };
    assert_eq!(ScriptOrigin::from_word(7 << 32 | 3), at(3, 7));
    assert_eq!(ScriptOrigin::from_word(0xffff_fffe_ffff_ffff), at(-1, -2));
    assert_eq!(
        ScriptOrigin::from_word(0x8000_0000_7fff_ffff),
        at(i32::MAX, i32::MIN)
    );
    assert_eq!(ScriptOrigin::from_word(0), at(0, 0));
    for word in [
        0u64,
        1,
        1 << 32,
        7 << 32 | 3,
        u64::MAX,
        0x8000_0000_7fff_ffff,
    ] {
        assert_eq!(ScriptOrigin::from_word(word).to_word(), word);
    }
    assert_eq!(origin_word((3, 7)), 7 << 32 | 3);
    assert_eq!(origin_word((-1, -2)), 0xffff_fffe_ffff_ffff);
}

#[test]
fn a_script_of_five_words_says_where_its_text_starts_in_its_resource() {
    for (first, second) in [
        ((0, 0), (3, 7)),
        ((-1, -2), (i32::MIN, i32::MAX)),
        ((i32::MAX, i32::MIN), (1, -1)),
        ((7, 3), (0, 1)),
    ] {
        let at = locations(scripted_at([Some(first), Some(second)]));
        for (location, (line, column)) in at.iter().zip([first, second]) {
            assert_eq!(location["origin_recorded"], true, "{location:#}");
            assert_eq!(location["line_offset"], line, "{location:#}");
            assert_eq!(location["column_offset"], column, "{location:#}");
        }
    }
}

#[test]
fn a_script_of_four_words_has_no_origin_recorded_which_is_not_0() {
    // A recorder of the JavaScript patch alone writes four words, and a stream
    // may hold both kinds of record.
    for origins in [[None, None], [None, Some((0, 0))], [Some((0, 0)), None]] {
        let at = locations(scripted_at(origins));
        for (location, origin) in at.iter().zip(origins) {
            match origin {
                None => {
                    assert_eq!(location["origin_recorded"], false, "{location:#}");
                    assert!(location["line_offset"].is_null(), "{location:#}");
                    assert!(location["column_offset"].is_null(), "{location:#}");
                }
                Some(_) => {
                    assert_eq!(location["origin_recorded"], true, "{location:#}");
                    assert_eq!(location["line_offset"], 0, "{location:#}");
                    assert_eq!(location["column_offset"], 0, "{location:#}");
                }
            }
        }
    }
}

#[test]
fn a_script_record_of_another_length_is_refused() {
    for words in [vec![0, 0, 0], vec![0, 0, 0, 8, 0, 0], vec![]] {
        let (mut w, _) = base();
        w.w.record(0x17, 3, &words);
        let (reason, word, message) = refused(finish(w));
        assert_eq!(reason, Reason::BadWord, "{} words", words.len());
        assert!(message.contains("4 or 5 words"), "{message}");
        assert!(word > 0);
    }
    // Five words, with flag 8 (no source) and any origin, are whole.
    let (mut w, _) = base();
    w.w.script_record_five(9, [0, 0, 0, NO_SOURCE, origin_word((4, -4))]);
    let (verdict, report) = read(finish(w));
    assert!(report.error.is_none(), "{:?}", report.error);
    // The script has no text, so condition 3 fails, as it does with four words.
    assert!(!verdict.whole);
}

#[test]
fn the_index_keeps_the_origin_of_a_script() {
    let words = scripted_at([Some((-5, 9)), None]);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    open(&disk, 1).build(None).unwrap();
    // Another reader of the same folder answers from the stored index.
    let again = open(&disk, 1);
    let registry = again.registry().unwrap();
    assert_eq!(
        registry.script(1).unwrap().origin,
        Some(crate::recording_stream::registry::ScriptOrigin {
            line_offset: -5,
            column_offset: 9
        })
    );
    assert_eq!(registry.script(2).unwrap().origin, None);
}
