//! An index built from one stream is never used for another. The index folder
//! lives beside the recording and outlives it, so a new recording in the
//! same place, or a stream that was cut short and written again, meets an
//! index that describes something else. The verdict of such a stream must
//! come from its own words.
use super::{
    files::{Disk, StreamSpec},
    reader::looped,
    writer::Writer,
};
use crate::recording_stream::{
    code_cache::CodeCache, reader::StreamReader, source::Recording, verify::Verdict,
};
use std::sync::Arc;

/// A reader with the default checkpoint spacing.
fn reader(disk: &Disk) -> StreamReader {
    let recording = Recording::open(disk.session()).unwrap().unwrap();
    StreamReader::open(&recording, disk.session(), 1, Arc::new(CodeCache::new())).unwrap()
}

fn built(disk: &Disk) -> (Verdict, u64) {
    let reader = reader(disk);
    let report = reader.build(None).unwrap();
    (reader.verdict(None).unwrap(), report.step)
}

fn write(disk: &Disk, words: Vec<u64>, state: &'static str) {
    disk.write(&[StreamSpec::new(1, words, state)], true);
}

#[test]
fn another_recording_in_the_same_place_is_read_from_its_own_words() {
    let disk = Disk::new();
    let (a, _) = looped(3, 2);
    write(&disk, a.clone(), "ended");
    let (verdict, steps_a) = built(&disk);
    assert!(verdict.whole, "{verdict:#?}");
    // Another recording, as long as the first or longer or shorter, written
    // over it, with the old index left where it was.
    for (name, (b, _)) in [
        ("longer", looped(6, 4)),
        ("shorter", looped(2, 1)),
        ("different", looped(5, 2)),
    ] {
        let disk_b = Disk::new();
        write(&disk_b, a.clone(), "ended");
        let _ = built(&disk_b);
        write(&disk_b, b.clone(), "ended");
        let (verdict, steps) = built(&disk_b);
        assert!(verdict.whole, "{name}: {verdict:#?}");
        let truth = super::decode::decode(b).step;
        assert_eq!(
            steps, truth,
            "{name}: the steps are those of the new stream"
        );
        assert_ne!(
            steps, steps_a,
            "{name}: the old stream's steps are not reused"
        );
    }
}

#[test]
fn a_stream_cut_shorter_than_its_index_is_read_from_its_own_words() {
    let disk = Disk::new();
    let (a, _) = looped(4, 3);
    write(&disk, a.clone(), "ended");
    let (whole, steps_a) = built(&disk);
    assert!(whole.whole && whole.ended_at.is_some());
    // The same stream's first part only, as a producer that died would leave.
    let cut = a[..a.len() / 2].to_vec();
    let truth = super::decode::decode(cut.clone());
    write(&disk, cut, "producer_gone");
    let (verdict, steps) = built(&disk);
    assert_eq!(
        verdict.ended_at, None,
        "the old index's stream_end is not this stream's: {verdict:#?}"
    );
    assert_eq!(steps, truth.step);
    assert_ne!(steps, steps_a);
}

#[test]
fn a_middle_that_differs_is_found_by_the_chunk_digest() {
    // Two streams of two chunks that agree in the first words and in the
    // words before the end of the index, and differ in one record between:
    // only the digest the recorder stored for the first chunk tells them apart.
    const RECORDS: u64 = 1_100_000;
    let make = |odd: bool| {
        let mut w = Writer::new();
        for k in 0..RECORDS {
            w.record(0x02, 0, &[if odd && k == 300_000 { 1 } else { k }]);
        }
        w.end(2);
        w.finish()
    };
    let (a, b) = (make(false), make(true));
    assert_eq!(a.len(), b.len());
    assert!(a.len() as u64 > crate::recording_stream::source::CHUNK_WORDS);
    let disk = Disk::new();
    write(&disk, a, "ended");
    let one = reader(&disk);
    one.build(None).unwrap();
    let first = one
        .with_index(|i| i.meta_text("ident_chunks"))
        .unwrap()
        .unwrap();
    assert!(
        first.starts_with("2:"),
        "both chunks are part of the identity: {first}"
    );
    // A note left in the index shows whether the index was kept or thrown away.
    one.with_index(|i| i.set_meta_text("note", "kept")).unwrap();
    drop(one);
    // The same files again: the index is kept.
    let again = reader(&disk);
    assert_eq!(
        again
            .with_index(|i| i.meta_text("note"))
            .unwrap()
            .as_deref(),
        Some("kept"),
        "an index of this very stream is kept"
    );
    drop(again);
    write(&disk, b, "ended");
    let two = reader(&disk);
    assert_eq!(
        two.with_index(|i| i.meta_text("note")).unwrap(),
        None,
        "an index of another stream is thrown away when the stream is opened"
    );
    let report = two.build(None).unwrap();
    assert!(report.reached_end && report.error.is_none(), "{report:?}");
    let second = two
        .with_index(|i| i.meta_text("ident_chunks"))
        .unwrap()
        .unwrap();
    assert_ne!(first, second, "the identity names the new chunks");
    assert!(two.verdict(None).unwrap().whole);
}
