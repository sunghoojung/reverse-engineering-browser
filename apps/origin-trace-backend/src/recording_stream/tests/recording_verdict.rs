//! The verdict of the recording as a whole, which is what `reb-recording-verify`
//! of the recorder answers, and the manifest of a recording that is still
//! being written.
use super::{
    files::{Disk, StreamSpec},
    reader::looped,
};
use crate::recording_stream::service::{RecordingSummary, Service};
use std::fs;

fn whole_stream(stream: u64) -> StreamSpec {
    StreamSpec::new(stream, looped(3, 1).0, "ended")
}

/// The summary after every stream the manifest or the folder names is indexed.
/// With `REB_RECORDING_VERIFY` naming a built `reb-recording-verify` (the
/// verifier of the recorder), the recording is also given to it, and the two
/// must agree on whether it is complete. The verifier does not check
/// condition 5, so no fixture here fails on that condition alone.
fn summary(disk: &Disk) -> RecordingSummary {
    let service = Service::new();
    let listing = service.list(disk.session()).unwrap().unwrap();
    for stream in &listing.streams {
        service
            .reader(disk.session(), stream.stream)
            .unwrap()
            .build(None)
            .unwrap();
    }
    let summary = service.list(disk.session()).unwrap().unwrap().recording;
    if let Ok(tool) = std::env::var("REB_RECORDING_VERIFY") {
        let out = std::process::Command::new(tool)
            .arg(disk.session().join("recording"))
            .output()
            .unwrap();
        let code = out.status.code().unwrap();
        assert!(
            code == 0 || code == 1,
            "the verifier failed to run: {out:?}"
        );
        assert_eq!(
            summary.complete,
            code == 0,
            "the reader and reb-recording-verify disagree: {summary:#?}\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    summary
}

fn reasons(s: &RecordingSummary) -> String {
    s.reasons.join(" | ")
}

#[test]
fn a_closed_recording_whose_streams_are_all_whole_is_complete() {
    let disk = Disk::new();
    disk.write(&[whole_stream(1), whole_stream(2)], true);
    let s = summary(&disk);
    assert!(s.complete && s.verdict == "complete", "{s:#?}");
    assert_eq!((s.streams, s.whole_streams), (2, 2));
    assert!(s.manifest_readable && s.closed && s.incomplete.is_empty());
}

#[test]
fn a_recording_still_being_written_is_pending_and_never_complete() {
    let disk = Disk::new();
    disk.write(&[whole_stream(1)], false);
    let s = summary(&disk);
    assert!(!s.complete && s.verdict == "pending", "{s:#?}");
    assert!(reasons(&s).contains("not closed"), "{}", reasons(&s));
    // Chunk files and no manifest yet: the recorder has not got that far.
    let disk = Disk::new();
    disk.write_stream(&whole_stream(1));
    let s = summary(&disk);
    assert!(!s.complete && s.verdict == "pending", "{s:#?}");
    assert!(!s.manifest_readable && s.manifest_error.is_none());
}

#[test]
fn a_recording_with_no_stream_recorded_nothing() {
    let disk = Disk::new();
    disk.write(&[], true);
    let s = summary(&disk);
    assert!(!s.complete && s.verdict == "not_complete", "{s:#?}");
    assert!(reasons(&s).contains("no stream"), "{}", reasons(&s));
    // Open, it may still get one.
    let disk = Disk::new();
    disk.write(&[], false);
    assert_eq!(summary(&disk).verdict, "pending");
}

#[test]
fn a_reason_the_manifest_lists_makes_the_recording_incomplete_even_when_every_stream_is_whole() {
    let disk = Disk::new();
    let streams = serde_json::Value::Array(vec![disk.write_stream(&whole_stream(1))]);
    disk.write_manifest_incomplete(streams.clone(), true, &["a producer gave up"]);
    let s = summary(&disk);
    // A reason in the manifest is condition 1 of every stream of the recording.
    assert_eq!(s.whole_streams, 0, "{s:#?}");
    assert!(!s.complete && s.verdict == "not_complete", "{s:#?}");
    assert_eq!(s.incomplete, ["a producer gave up"]);
    // Also while it is open: the reason stands, whatever comes later.
    disk.write_manifest_incomplete(streams, false, &["a producer gave up"]);
    assert_eq!(summary(&disk).verdict, "not_complete");
}

#[test]
fn a_stream_folder_the_manifest_does_not_list_decides_a_closed_recording() {
    let disk = Disk::new();
    let one = disk.write_stream(&whole_stream(1));
    // Stream 2 is on disk and not in the manifest.
    disk.write_stream(&whole_stream(2));
    disk.write_manifest(serde_json::Value::Array(vec![one.clone()]), true);
    let s = summary(&disk);
    assert!(!s.complete && s.verdict == "not_complete", "{s:#?}");
    assert_eq!(s.unlisted_streams, [2]);
    assert_eq!(s.streams, 1);
    // While the recorder still writes, the manifest may list it later.
    disk.write_manifest(serde_json::Value::Array(vec![one]), false);
    let s = summary(&disk);
    assert_eq!(s.verdict, "pending", "{s:#?}");
    assert_eq!(s.unlisted_streams, [2]);
}

#[test]
fn a_manifest_that_lists_a_stream_twice_cannot_be_read() {
    let disk = Disk::new();
    let one = disk.write_stream(&whole_stream(1));
    disk.write_manifest(serde_json::Value::Array(vec![one.clone(), one]), true);
    let s = summary(&disk);
    assert!(!s.manifest_readable, "{s:#?}");
    assert!(
        s.manifest_error
            .as_deref()
            .unwrap()
            .contains("more than once"),
        "{s:#?}"
    );
    assert!(!s.complete && s.verdict == "not_complete");
}

#[test]
fn a_stream_the_recorder_lost_part_of_is_not_whole_in_any_state_it_names() {
    for state in ["lost", "gave_up", "disk_full", "producer_gone"] {
        let disk = Disk::new();
        let mut spec = whole_stream(1);
        spec.state = state;
        disk.write(&[spec], true);
        let s = summary(&disk);
        // A producer that died leaves a stream that can still be whole, by the
        // contract's rule for a cut record; the others say that data is gone.
        if state == "producer_gone" {
            continue;
        }
        assert!(!s.complete, "{state}: {s:#?}");
        assert_eq!(s.verdict, "not_complete", "{state}");
        assert!(
            reasons(&s).contains("not whole"),
            "{state}: {}",
            reasons(&s)
        );
    }
}

#[test]
fn names_that_are_not_stream_numbers_are_not_streams() {
    let disk = Disk::new();
    disk.write(&[whole_stream(1)], true);
    let streams = disk.session().join("recording/streams");
    fs::write(streams.join(".DS_Store"), b"x").unwrap();
    fs::create_dir_all(streams.join("notes")).unwrap();
    fs::write(streams.join("1/.hidden"), b"x").unwrap();
    fs::write(streams.join("1/0.rebr.tmp"), b"x").unwrap();
    let s = summary(&disk);
    assert!(s.complete, "{s:#?}");
    assert!(s.unlisted_streams.is_empty());
}

#[test]
fn a_chunk_without_a_digest_is_pending_while_the_recorder_writes_and_a_failure_after() {
    // The recorder lists no digest for the chunk it still holds open.
    let disk = Disk::new();
    let mut spec = whole_stream(1);
    spec.open_chunk = true;
    spec.state = "writing";
    let entry = disk.write_stream(&spec);
    assert!(entry["chunks"][0]["sha256"].is_null());
    disk.write_manifest(serde_json::Value::Array(vec![entry.clone()]), false);
    let service = Service::new();
    let reader = service.reader(disk.session(), 1).unwrap();
    reader.build(None).unwrap();
    let verdict = reader.verdict(None).unwrap();
    let two = verdict.conditions.iter().find(|c| c.number == 2).unwrap();
    assert_eq!(two.state, "pending", "{verdict:#?}");
    assert!(!verdict.whole);
    // A closed recording whose chunk has no digest: one that never came is a
    // failure, not a wait.
    let disk = Disk::new();
    let mut entry = disk.write_stream(&whole_stream(1));
    entry["chunks"][0]["sha256"] = serde_json::Value::Null;
    disk.write_manifest(serde_json::Value::Array(vec![entry]), true);
    let reader = Service::new().reader(disk.session(), 1).unwrap();
    let verdict = reader.verdict(None).unwrap();
    let two = verdict.conditions.iter().find(|c| c.number == 2).unwrap();
    assert_eq!(two.state, "fail", "{verdict:#?}");
    // Closed with its digest, the same words are whole.
    let disk = Disk::new();
    disk.write(&[whole_stream(1)], true);
    assert!(summary(&disk).complete);
}
