//! The verdict's five conditions, each broken in turn, and the reader's
//! judgement of the last word a killed producer stored.
use super::{
    decode::decode_source,
    files::{Disk, StreamSpec},
    js_cases::countdown_world,
    reader::{looped_world, open},
    writer::header,
};
use crate::recording_stream::{
    error::Reason,
    source::{MemorySource, ProducerGone},
    verify::Verdict,
    words::{Word, classify},
};

fn verdict(words: Vec<u64>, state: &'static str, closed: bool) -> Verdict {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, state)], closed);
    open(&disk, 1).verdict(None).unwrap()
}

fn base() -> Vec<u64> {
    looped_world(20, 2).finish().0
}

fn failure(v: &Verdict) -> (u8, Option<u64>) {
    let f = v
        .first_failure
        .as_ref()
        .unwrap_or_else(|| panic!("no failure: {v:#?}"));
    (f.condition, f.word)
}

/// Where each word that starts something stands: records are skipped over
/// whole, because blob bytes can look like any word.
fn starts(words: &[u64]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        out.push(i);
        i += match classify(words[i]) {
            Word::Header(h) => 1 + h.count as usize,
            _ => 1,
        };
    }
    out
}

fn record_at(words: &[u64], kind: u8) -> usize {
    starts(words)
        .into_iter()
        .find(|&i| matches!(classify(words[i]), Word::Header(h) if h.kind == kind))
        .unwrap_or_else(|| panic!("no record of kind {kind:#x}"))
}

#[test]
fn a_whole_stream_reports_its_coverage() {
    let v = verdict(base(), "ended", true);
    assert!(v.whole && v.verdict == "whole", "{v:#?}");
    let c = v.coverage.unwrap();
    assert_eq!(
        (c.bits, c.javascript, c.wasm, c.outside_inputs),
        (3, true, true, false)
    );
    let mut words = base();
    let at = record_at(&words, 0x01);
    words[at + 4] = 7;
    let v = verdict(words, "ended", true);
    assert!(v.whole && v.coverage.unwrap().outside_inputs);
}

#[test]
fn a_stream_without_both_coverage_bits_is_not_whole() {
    for (bits, missing) in [
        (1u64, "Wasm"),
        (2, "JavaScript"),
        (0, "JavaScript and Wasm"),
        (4, "JavaScript and Wasm"),
    ] {
        let mut words = base();
        let at = record_at(&words, 0x01);
        words[at + 4] = bits;
        let v = verdict(words, "ended", true);
        assert!(!v.whole && v.verdict == "not_whole");
        assert_eq!(failure(&v), (3, Some(0)), "coverage {bits}");
        assert!(
            v.first_failure.unwrap().message.contains(missing),
            "coverage {bits}"
        );
        assert_eq!(v.coverage.unwrap().bits, bits);
    }
}

#[test]
fn the_manifest_decides_condition_one() {
    let v = verdict(base(), "ended", false);
    assert_eq!(v.verdict, "pending");
    assert_eq!(v.conditions[0].state, "pending");
    assert!(v.conditions[1..].iter().all(|c| c.state == "pass"));
    for state in ["gave_up", "disk_full"] {
        let v = verdict(base(), state, true);
        assert_eq!(v.first_failure.as_ref().unwrap().condition, 1, "{state}");
        assert!(!v.whole);
    }
    let v = verdict(base(), "writing", false);
    assert_eq!(v.verdict, "pending");
    // A closed manifest that does not list the stream.
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(2, base(), "ended")], true);
    let v = open(&disk, 1);
    let v = v.verdict(None).unwrap();
    assert_eq!(v.state, "unlisted");
}

#[test]
fn a_count_and_its_word_agree() {
    let disk = Disk::new();
    let entry = disk.write_stream(&StreamSpec::new(1, base(), "ended"));
    for (discarded, says) in [(1, "discarded 1 word"), (2, "discarded 2 words")] {
        let mut entry = entry.clone();
        entry["discarded_words"] = discarded.into();
        disk.write_manifest(serde_json::json!([entry]), true);
        let v = open(&disk, 1).verdict(None).unwrap();
        let message = &v.first_failure.as_ref().unwrap().message;
        assert!(message.ends_with(says), "{message}");
    }
}

#[test]
fn damaged_chunks_name_their_first_word() {
    let disk = Disk::new();
    let words = base();
    disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
    // One flipped bit in a word: the digest no longer matches.
    let path = disk.chunk_path(1, 0);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[64 + 8 * 20] ^= 4;
    std::fs::write(&path, &bytes).unwrap();
    let v = open(&disk, 1).verdict(None).unwrap();
    assert_eq!(failure(&v), (2, Some(0)), "{v:#?}");
    assert!(v.first_failure.as_ref().unwrap().message.contains("digest"));
    // A chunk that is not on disk.
    std::fs::remove_file(&path).unwrap();
    let v = open(&disk, 1).verdict(None).unwrap();
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 2);
    // A chunk of the wrong stream.
    disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[16] = 9;
    std::fs::write(&path, &bytes).unwrap();
    let v = open(&disk, 1).verdict(None).unwrap();
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 2);
    // Fewer words in the manifest than on disk.
    disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
    let manifest = disk.session().join("recording/manifest.json");
    let text = std::fs::read_to_string(&manifest).unwrap().replacen(
        &format!("\"words\":{}", words.len()),
        &format!("\"words\":{}", words.len() - 1),
        1,
    );
    std::fs::write(&manifest, text).unwrap();
    let v = open(&disk, 1).verdict(None).unwrap();
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 2, "{v:#?}");
}

#[test]
fn self_indexes_and_stream_end_are_checked() {
    let mut words = base();
    let end = record_at(&words, 0x08);
    words[end + 1] += 1;
    let v = verdict(words, "ended", true);
    assert_eq!(failure(&v), (3, Some(end as u64)));
    // An ended stream with no stream_end.
    let words = base();
    let end = record_at(&words, 0x08);
    let v = verdict(words[..end].to_vec(), "ended", true);
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 3);
    // Words after stream_end.
    let mut words = base();
    words.push(0b11);
    let v = verdict(words, "ended", true);
    assert!(!v.whole, "{v:#?}");
    // A checkpoint that names another index.
    let mut w = looped_world(3, 1);
    w.w.checkpoint();
    let mut words = w.finish().0;
    let at = record_at(&words, 0x07);
    words[at + 1] = 99;
    assert_eq!(
        failure(&verdict(words, "ended", true)),
        (3, Some(at as u64))
    );
}

#[test]
fn a_cut_record_fails_unless_the_producer_died() {
    let words = base();
    let event = record_at(&words, 0x03);
    let cut = words[..event + 10].to_vec();
    let v = verdict(cut.clone(), "ended", true);
    assert_eq!(failure(&v), (4, Some(event as u64)), "{v:#?}");
    let v = verdict(cut, "producer_gone", true);
    assert!(v.whole, "{v:#?}");
    assert_eq!(v.cut_at, Some(event as u64));
}

#[test]
fn a_record_kind_the_reader_does_not_decode_makes_the_stream_not_understood() {
    let mut w = looped_world(3, 1);
    // 0x3e is reserved: no reader decodes it yet.
    w.w.record(0x3e, 0, &[1]);
    let at = w.w.words.len() as u64 - 2;
    let v = verdict(w.finish().0, "ended", true);
    assert_eq!(failure(&v), (5, Some(at)), "{v:#?}");
    assert!(
        v.first_failure
            .unwrap()
            .message
            .contains("not fully understood")
    );
    assert_eq!(v.unknown_records, 1);
}

#[test]
fn code_the_stream_does_not_define_is_a_condition_five_failure() {
    let mut words = base();
    // Drop the module's definition record: the first call has no code.
    let at = record_at(&words, 0x20);
    let count = match classify(words[at]) {
        Word::Header(h) => h.count as usize,
        _ => unreachable!(),
    };
    words.drain(at..at + 1 + count);
    let v = verdict(words, "ended", true);
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 5, "{v:#?}");
}

#[test]
fn a_javascript_entry_needs_a_realm_before_it() {
    let (mut words, _) = countdown_world(2, false).finish();
    let at = record_at(&words, 0x15);
    words.remove(at);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let report = open(&disk, 1).build(None).unwrap();
    assert_eq!(report.error.unwrap().reason, Reason::Inconsistent);
}

#[test]
fn a_wasm_entry_names_no_caller_when_no_javascript_frame_is_below() {
    let mut words = base();
    let at = record_at(&words, 0x22);
    // The entry's words: the caller offset is 2^32 - 1 here.
    assert_eq!(words[at + 1], u32::MAX as u64, "the writer's entry word");
    words[at + 1] = 5;
    let v = verdict(words, "ended", true);
    assert_eq!(v.first_failure.as_ref().unwrap().condition, 5, "{v:#?}");
}

// ---- the last word of a stream whose producer died ----

fn trusted(words: &[u64]) -> super::decode::Decoded {
    decode_source(&MemorySource(words.to_vec()))
}
fn untrusted(words: &[u64]) -> super::decode::Decoded {
    decode_source(&ProducerGone(MemorySource(words.to_vec())))
}

/// The stream up to the end of the last instruction, no `stream_end`.
fn unfinished(extra: impl FnOnce(&mut super::reference::World)) -> Vec<u64> {
    let mut w = looped_world(6, 1);
    extra(&mut w);
    w.w.finish()
}

#[test]
fn the_last_word_counts_when_it_is_a_branch_word_an_entry_or_an_empty_header() {
    // A branch word: the decisions of the loop.
    let words = unfinished(|_| {});
    let last = *words.last().unwrap();
    assert!(matches!(classify(last), Word::Branch { bits } if bits > 0));
    let (t, u) = (trusted(&words), untrusted(&words));
    assert!(t.is_end() && u.is_end());
    assert_eq!((t.step, t.steps.len()), (u.step, u.steps.len()));
    assert_eq!(u.cut, None);
    // An empty header: task_end names no words.
    let words = unfinished(|w| w.w.record(0x0a, 1, &[]));
    assert!(matches!(classify(*words.last().unwrap()), Word::Header(h) if h.count == 0));
    let u = untrusted(&words);
    assert!(u.is_end() && u.cut.is_none(), "{u:?}");
    // An entry: a JavaScript function entered and nothing after it.
    let (full, _) = countdown_world(1, false).finish();
    let entry = starts(&full)
        .into_iter()
        .find(|&i| matches!(classify(full[i]), Word::Entry(_)))
        .unwrap();
    let words = full[..=entry].to_vec();
    let (t, u) = (trusted(&words), untrusted(&words));
    assert!(t.is_end() && u.is_end());
    assert_eq!((t.frames_left, u.frames_left), (1, 1));
    assert_eq!(u.cut, None);
}

#[test]
fn a_header_that_names_words_starts_a_cut_record() {
    let words = unfinished(|w| w.w.record(0x02, 0, &[7]));
    let header_at = words.len() as u64 - 2;
    let without = &words[..words.len() - 1];
    for decoded in [trusted(without), untrusted(without)] {
        assert!(decoded.is_end());
        assert_eq!(decoded.cut, Some(header_at));
    }
}

#[test]
fn among_a_records_words_the_last_word_is_no_evidence_whatever_its_value() {
    for value in [7u64, 1, 0, u64::MAX, 1 << 63 | 1] {
        let words = unfinished(|w| w.w.record(0x02, 0, &[value]));
        let header_at = words.len() as u64 - 2;
        // Trusted, the record is whole. Untrusted, it is cut: the stored
        // word may be the empty branch word V8 prepared before the real one.
        let t = trusted(&words);
        assert!(t.is_end(), "value {value:#x}: {t:?}");
        assert_eq!(t.cut, None, "value {value:#x}");
        let u = untrusted(&words);
        assert!(u.is_end(), "value {value:#x}: {u:?}");
        assert_eq!(u.cut, Some(header_at), "value {value:#x}");
    }
    // The same inside a long record: the event copy's own last word.
    let words = unfinished(|w| w.w.record(0x03, 0, &super::reader::event(501, 9)));
    let header_at = words.len() as u64 - 41;
    assert_eq!(trusted(&words).cut, None);
    assert_eq!(untrusted(&words).cut, Some(header_at));
    // Words that are not last stay evidence in either reading.
    let words = unfinished(|w| {
        w.w.record(0x02, 0, &[1]);
        w.w.record(0x0a, 1, &[]);
    });
    assert_eq!(untrusted(&words).cut, None);
}

#[test]
fn a_last_word_of_zero_holds_nothing_and_a_zero_elsewhere_is_damage() {
    let words = unfinished(|_| {});
    let mut with_zero = words.clone();
    with_zero.push(0);
    let u = untrusted(&with_zero);
    assert!(u.is_end() && u.cut.is_none(), "{u:?}");
    assert_eq!(u.step, untrusted(&words).step);
    assert_eq!(trusted(&with_zero).reason(), Some(Reason::BadWord));
    // A zero with words after it is no word of a killed producer.
    let mut inside = words.clone();
    inside.push(0);
    inside.push(header(0x0a, 0, 1));
    assert_eq!(untrusted(&inside).reason(), Some(Reason::BadWord));
    // The lone word of a producer killed before its first.
    let u = untrusted(&[0]);
    assert!(u.is_end() && u.steps.is_empty());
    let v = verdict(vec![0], "producer_gone", true);
    assert_eq!(failure(&v), (3, Some(0)));
    assert!(
        v.first_failure
            .unwrap()
            .message
            .contains("before it stored its first word")
    );
    // An ended stream with a lone zero is damaged, not killed.
    let v = verdict(vec![0], "ended", true);
    assert!(!v.whole);
}
