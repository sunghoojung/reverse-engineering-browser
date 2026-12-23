//! Files that changed after they were indexed. An index and a digest that was
//! taken once say something about the files as they were then; an answer is
//! about the files as they are now.
use super::{
    files::{Disk, StreamSpec},
    reader::looped,
    writer::Writer,
};
use crate::recording_stream::{
    chunk_check::{Words, known},
    code_cache::CodeCache,
    reader::{Place, Progress, StreamReader},
    service::Service,
    source::Recording,
    steps::{Cursor, Detail},
    verify::Verdict,
};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::FileExt,
    path::Path,
    sync::Arc,
    time::Duration,
};

fn open(session: &Path) -> StreamReader {
    let recording = Recording::open(session).unwrap().unwrap();
    StreamReader::open(&recording, session, 1, Arc::new(CodeCache::new())).unwrap()
}

/// What a request about steps does before it reads anything.
fn asked(reader: &StreamReader, session: &Path) -> Progress {
    reader
        .recheck(&Recording::open(session).unwrap().unwrap())
        .unwrap();
    reader.progress().unwrap()
}

/// A whole recording of one stream, indexed and found whole.
fn indexed() -> (Disk, StreamReader) {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, looped(3, 2).0, "ended")], true);
    let reader = open(disk.session());
    assert!(reader.verdict(None).unwrap().whole);
    let progress = asked(&reader, disk.session());
    assert!(
        progress.complete && progress.error.is_none(),
        "{progress:?}"
    );
    (disk, reader)
}

/// Lets the clock of a coarse file system move on, so that what is written
/// next has another time than what was read.
fn later() {
    std::thread::sleep(Duration::from_millis(30));
}

/// Changes one bit in the middle of a chunk, in place, and nothing else.
fn flip(path: &Path) {
    later();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let at = 64 + (file.metadata().unwrap().len() - 64) / 16 * 8;
    let mut byte = [0u8];
    file.read_exact_at(&mut byte, at).unwrap();
    file.write_all_at(&[byte[0] ^ 1], at).unwrap();
}

fn fails_on_files(verdict: &Verdict, message: &str) {
    assert_eq!(verdict.verdict, "not_whole", "{verdict:#?}");
    let first = verdict.first_failure.as_ref().unwrap();
    assert!(
        first.condition == 2 && first.message.contains(message),
        "{first:?}"
    );
}

fn names_files(progress: &Progress, message: &str) {
    let error = progress.error.as_ref().expect("the damage is named");
    assert!(
        error.reason == "container" && error.message.contains(message),
        "{error:?}"
    );
}

#[test]
fn a_bit_flipped_after_the_index_was_built_is_found_by_every_reader() {
    let (disk, running) = indexed();
    flip(&disk.chunk_path(1, 0));
    // The backend that built the index, and one started on what it left.
    let restarted = open(disk.session());
    for reader in [&running, &restarted] {
        names_files(
            &asked(reader, disk.session()),
            "chunk 0 does not hash to its digest",
        );
        fails_on_files(
            &reader.verdict(None).unwrap(),
            "chunk 0 does not hash to its digest",
        );
    }
    // The service says it for the whole recording.
    let service = Service::new();
    let listing = service.list(disk.session()).unwrap().unwrap();
    assert_eq!(listing.recording.verdict, "not_complete");
}

#[test]
fn an_index_of_words_that_are_gone_is_built_again() {
    let (disk, reader) = indexed();
    let note = |reader: &StreamReader| reader.with_index(|i| i.meta_text("note")).unwrap();
    reader
        .with_index(|i| i.set_meta_text("note", "kept"))
        .unwrap();
    // The same bytes written again: another stamp, the same digest.
    later();
    let path = disk.chunk_path(1, 0);
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(asked(&reader, disk.session()).error.is_none());
    assert_eq!(note(&reader).as_deref(), Some("kept"));
    // Other bytes: what the index says is not about them.
    flip(&path);
    asked(&reader, disk.session());
    assert_eq!(note(&reader), None);
    reader.build(None).unwrap();
    reader
        .with_index(|i| i.set_meta_text("note", "of the damaged file"))
        .unwrap();
    // The recorded bytes put back: the index of the damaged ones goes too.
    later();
    fs::write(&path, &bytes).unwrap();
    asked(&reader, disk.session());
    assert_eq!(note(&reader), None);
    assert!(reader.verdict(None).unwrap().whole);
}

#[test]
fn a_chunk_that_is_gone_is_named_and_not_read_as_a_stream_of_no_steps() {
    let (disk, running) = indexed();
    let path = disk.chunk_path(1, 0);
    let aside = disk.session().join("aside.rebr");
    fs::rename(&path, &aside).unwrap();
    let restarted = open(disk.session());
    for reader in [&running, &restarted] {
        names_files(&asked(reader, disk.session()), "chunk 0 is not on disk");
        fails_on_files(&reader.verdict(None).unwrap(), "chunk 0 is not on disk");
    }
    // Put back, the stream is what it was.
    fs::rename(&aside, &path).unwrap();
    for reader in [&running, &restarted] {
        assert!(asked(reader, disk.session()).error.is_none());
        assert!(reader.verdict(None).unwrap().whole);
    }
}

#[test]
fn a_walk_that_stops_where_the_files_do_says_nothing_of_the_streams_end() {
    // Records of two words after a start of five, so one crosses the end of the
    // first chunk. A killed producer would excuse a record cut there.
    let mut w = Writer::new();
    for k in 0..1_100_000u64 {
        w.record(0x02, 0, &[k]);
    }
    w.end(2);
    let words = w.finish();
    for (state, gone) in [("ended", 1), ("producer_gone", 1), ("producer_gone", 0)] {
        let disk = Disk::new();
        disk.write(&[StreamSpec::new(1, words.clone(), state)], true);
        fs::remove_file(disk.chunk_path(1, gone)).unwrap();
        let reader = open(disk.session());
        let verdict = reader.verdict(None).unwrap();
        fails_on_files(&verdict, &format!("chunk {gone} is not on disk"));
        for condition in &verdict.conditions[2..] {
            assert_eq!(condition.state, "pending", "{state} {condition:?}");
            let message = condition.message.as_deref().unwrap();
            assert!(message.starts_with("the files hold "), "{message}");
        }
    }
}

#[test]
fn a_chunk_cut_under_a_running_reader_is_named_and_what_is_left_is_read() {
    let (disk, reader) = indexed();
    let path = disk.chunk_path(1, 0);
    let bytes = fs::read(&path).unwrap();
    let whole = reader.words();
    later();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(64 + whole / 2 * 8)
        .unwrap();
    names_files(&asked(&reader, disk.session()), "the file holds");
    assert_eq!(reader.words(), whole / 2);
    let verdict = reader.verdict(None).unwrap();
    fails_on_files(&verdict, "the file holds");
    // The steps come from the words that are there, never past them.
    assert!(reader.progress().unwrap().indexed_words <= whole / 2);
    later();
    fs::write(&path, &bytes).unwrap();
    assert!(asked(&reader, disk.session()).error.is_none());
    assert!(reader.verdict(None).unwrap().whole);
}

#[test]
fn a_file_put_in_a_chunks_place_is_read_and_not_the_one_held_open() {
    let (disk, reader) = indexed();
    let path = disk.chunk_path(1, 0);
    let bytes = fs::read(&path).unwrap();
    let other = disk.session().join("other.rebr");
    fs::write(&other, &bytes).unwrap();
    flip(&other);
    fs::rename(&other, &path).unwrap();
    names_files(
        &asked(&reader, disk.session()),
        "chunk 0 does not hash to its digest",
    );
}

#[test]
fn a_copy_of_a_session_keeps_its_index_until_its_digests_are_taken() {
    let (disk, reader) = indexed();
    reader
        .with_index(|i| i.set_meta_text("note", "kept"))
        .unwrap();
    drop(reader);
    let copy = tempfile::tempdir().unwrap();
    for file in [
        "recording/manifest.json",
        "recording/streams/1/0.rebr",
        "recording-index/1.sqlite",
    ] {
        let (from, to) = (disk.session().join(file), copy.path().join(file));
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(&from, &to).unwrap();
        let modified = fs::metadata(&from).unwrap().modified().unwrap();
        File::options()
            .write(true)
            .open(&to)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }
    let reader = open(copy.path());
    let taken_here = |reader: &StreamReader| {
        let chunk = &reader.files.table().chunks[0];
        reader
            .with_index(|index| Ok(known(index)?[&0].matches(chunk, &known(index)?[&0].digest)))
            .unwrap()
    };
    assert!(asked(&reader, copy.path()).error.is_none());
    assert_eq!(
        taken_here(&reader),
        None,
        "a request does not hash a copy again"
    );
    // The verdict is about these files, so it does.
    assert!(reader.verdict(None).unwrap().whole);
    assert_eq!(taken_here(&reader), Some(true));
    assert_eq!(
        reader
            .with_index(|i| i.meta_text("note"))
            .unwrap()
            .as_deref(),
        Some("kept")
    );
}

#[test]
fn a_digest_an_older_reader_took_is_taken_again() {
    let (disk, reader) = indexed();
    // What it remembered had no stamp: the digest, the words and the bytes.
    let words = reader.words();
    let digest = reader.entry().unwrap().chunks[0].sha256.clone().unwrap();
    let old = format!("{digest}:{words}:{}", 64 + words * 8);
    reader
        .with_index(|i| i.set_meta_text("digest:0", &old))
        .unwrap();
    drop(reader);
    flip(&disk.chunk_path(1, 0));
    let reader = open(disk.session());
    names_files(
        &asked(&reader, disk.session()),
        "chunk 0 does not hash to its digest",
    );
}

#[test]
fn the_worker_takes_the_digests_nobody_asked_for() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, looped(3, 2).0, "ended")], true);
    flip(&disk.chunk_path(1, 0));
    let service = Service::new();
    let reader = service.reader(disk.session(), 1).unwrap();
    // No listing is ever asked for: a read of steps alone comes to say it.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while reader.progress().unwrap().error.is_none() {
        assert!(std::time::Instant::now() < deadline, "never named");
        std::thread::sleep(Duration::from_millis(20));
    }
    let known = reader.with_index(|index| known(index)).unwrap();
    assert_eq!(known[&0].words, Words::Differ);
}

#[test]
fn only_the_chunk_that_changed_is_hashed_again() {
    let disk = Disk::new();
    let mut w = Writer::new();
    for k in 0..1_100_000u64 {
        w.record(0x02, 0, &[k]);
    }
    w.end(2);
    disk.write(&[StreamSpec::new(1, w.finish(), "ended")], true);
    let reader = open(disk.session());
    assert!(reader.verdict(None).unwrap().whole);
    let before = reader.with_index(|index| known(index)).unwrap();
    assert_eq!(before.len(), 2);
    flip(&disk.chunk_path(1, 1));
    let progress = asked(&reader, disk.session());
    names_files(&progress, "chunk 1 does not hash to its digest");
    let after = reader.with_index(|index| known(index)).unwrap();
    assert_eq!(
        after[&0], before[&0],
        "the digest of the other chunk is kept"
    );
    assert_eq!(after[&1].words, Words::Differ);
}

#[test]
fn a_manifest_that_is_gone_after_its_report_is_a_loss_and_not_a_recorder_that_is_late() {
    let report = |disk: &Disk| {
        fs::write(
            disk.session().join("recording-verification.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema": "reb-recording-verification-v1", "complete": true,
                "manifest_readable": true, "condition_5_checked": false,
                "browser_reasons": [], "closed": true, "words": 1, "session_id": "42",
                "incomplete": [], "unlisted_streams": [], "whole_streams": 1,
                "streams": [{"stream": 1, "process_id": 1, "thread_id": 1, "thread_kind": 1,
                    "words": 1, "records": 1, "whole": true, "failures": [], "state": "ended",
                    "conditions": [true, true, true, true]}],
            }))
            .unwrap(),
        )
        .unwrap();
    };
    let (disk, reader) = indexed();
    fs::remove_file(disk.session().join("recording/manifest.json")).unwrap();
    // No report: a recorder may not have written it yet.
    let service = Service::new();
    let listed = |service: &Service| service.list(disk.session()).unwrap().unwrap().recording;
    assert_eq!(listed(&service).verdict, "pending");
    report(&disk);
    let recording = listed(&service);
    assert_eq!(recording.verdict, "not_complete");
    assert!(
        recording.reasons[0].contains("recording/manifest.json is gone"),
        "{recording:#?}"
    );
    names_files(
        &asked(&reader, disk.session()),
        "recording/manifest.json is gone",
    );
    // The whole folder.
    fs::remove_dir_all(disk.session().join("recording")).unwrap();
    let recording = listed(&service);
    assert_eq!(recording.verdict, "not_complete");
    assert!(
        recording.reasons[0].contains("the folder recording/ is gone"),
        "{recording:#?}"
    );
    // A capture clear took it, and says so.
    later();
    fs::write(
        disk.session().join("events.jsonl.cleared-v1.jsonl"),
        b"{}\n",
    )
    .unwrap();
    assert!(service.list(disk.session()).unwrap().is_none());
}

/// The first page of a stream, forward and backward, as the route reads it.
fn pages(reader: &StreamReader) -> String {
    let budget = Duration::from_secs(5);
    let page = reader
        .steps(Place::Step(0), 0, Detail::Call, 500, budget)
        .unwrap();
    let before = reader
        .steps_before(Cursor { step: 0, skip: 1 }, Detail::Call, 500, budget)
        .unwrap();
    let word = reader
        .steps(Place::Word(3), 0, Detail::Call, 500, budget)
        .unwrap();
    serde_json::json!([page, before, word]).to_string()
}

#[test]
fn steps_are_read_before_the_index_is_begun_and_after_the_last_file_is_gone() {
    let (disk, indexed) = indexed();
    let whole = pages(&indexed);
    // Nobody has built the index of this copy yet.
    let copy = Disk::new();
    copy.write(&[StreamSpec::new(1, looped(3, 2).0, "ended")], true);
    let fresh = open(copy.session());
    let progress = asked(&fresh, copy.session());
    assert_eq!((progress.checkpoints, progress.complete), (0, false));
    assert_eq!(pages(&fresh), whole);
    // No file is left to begin one with: an empty page, and the reason.
    fs::remove_file(disk.chunk_path(1, 0)).unwrap();
    names_files(&asked(&indexed, disk.session()), "chunk 0");
    let page = indexed
        .steps(Place::Step(0), 0, Detail::Call, 500, Duration::from_secs(5))
        .unwrap();
    assert!(page.items.is_empty() && page.at_end && page.next.is_none());
}
