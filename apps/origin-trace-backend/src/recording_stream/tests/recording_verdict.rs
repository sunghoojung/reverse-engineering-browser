//! The verdict of the recording as a whole, which is what `reb-recording-verify`
//! of the recorder answers, and the manifest of a recording that is still
//! being written.
use super::{
    files::{Disk, StreamSpec},
    inputs::stream_with_marks,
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
pub(super) fn summary(disk: &Disk) -> RecordingSummary {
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
            matches!(code, 0 | 1 | 3),
            "the verifier failed to run: {out:?}"
        );
        assert_eq!(
            summary.complete,
            code == 0,
            "the reader and reb-recording-verify disagree: {summary:#?}\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
        // Both judge the inputs of a light recording: the reader by decoding,
        // the verifier by the marks alone.
        assert_eq!(
            summary.verdict == "inputs_complete",
            code == 3,
            "the reader and reb-recording-verify disagree: {summary:#?}\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    summary
}

pub(super) fn reasons(s: &RecordingSummary) -> String {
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

/// What is wrong with the recording is wrong with every stream, and a recording
/// of many tabs has many of both, so the list says each reason once.
#[test]
fn a_reason_that_many_streams_share_is_said_once() {
    let disk = Disk::new();
    let streams: Vec<_> = (1..=20)
        .map(|n| disk.write_stream(&whole_stream(n)))
        .collect();
    let why: Vec<String> = (1..=30)
        .map(|owner| format!("page process {owner} has no stream"))
        .collect();
    let why: Vec<&str> = why.iter().map(String::as_str).collect();
    disk.write_manifest_incomplete(streams.into(), true, &why);
    let service = Service::new();
    let listing = service.list(disk.session()).unwrap().unwrap();
    let all = serde_json::to_string(&listing).unwrap();
    for reason in &why[1..] {
        // In `incomplete` and in `reasons`.
        assert_eq!(all.matches(&format!("{reason}\"")).count(), 2, "{reason}");
    }
    let first = "the recording says it is incomplete: page process 1 has no stream \
                 (and 29 more in recording.incomplete)";
    for stream in &listing.streams {
        let verdict = stream.verdict.as_ref().unwrap();
        assert_eq!(verdict.first_failure.as_ref().unwrap().message, first);
    }
    let reasons = &listing.recording.reasons;
    assert_eq!(reasons.len(), 31, "{reasons:#?}");
    let numbers: Vec<_> = (1..=20).map(|n: u64| n.to_string()).collect();
    assert_eq!(
        reasons[30],
        format!("streams {} are not whole: {first}", numbers.join(", "))
    );
}

/// A browser prepares stream folders for threads that may never come.
#[test]
fn many_folders_the_manifest_does_not_list_are_counted_and_listed_once() {
    let disk = Disk::new();
    let one = disk.write_stream(&whole_stream(1));
    for stream in 2..=40 {
        disk.write_stream(&whole_stream(stream));
    }
    disk.write_manifest(vec![one].into(), true);
    let s = summary(&disk);
    assert_eq!(s.unlisted_streams, (2..=40).collect::<Vec<u64>>());
    let said = "39 stream folders are not in the manifest: see recording.unlisted_streams";
    assert_eq!(
        s.reasons,
        [said.into(), format!("stream 1 is not whole: {said}")]
    );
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

/// A running recorder has a folder ready for each thread that may still start.
#[test]
fn a_folder_that_waits_for_a_thread_is_no_stream_until_it_holds_something() {
    let disk = Disk::new();
    let one = disk.write_stream(&whole_stream(1));
    let streams = disk.session().join("recording/streams");
    for folder in 2..=32 {
        fs::create_dir_all(streams.join(folder.to_string())).unwrap();
    }
    // A chunk that cannot be read is something, and stays in sight.
    fs::write(streams.join("9/0.rebr"), b"cut").unwrap();
    let list = |closed: bool| {
        let streams = serde_json::Value::Array(vec![one.clone()]);
        disk.write_manifest(streams, closed);
        let listing = Service::new().list(disk.session()).unwrap().unwrap();
        let numbers: Vec<u64> = listing.streams.iter().map(|s| s.stream).collect();
        (listing.recording, numbers)
    };
    let (running, numbers) = list(false);
    assert_eq!(numbers, [1, 9]);
    assert_eq!(running.waiting_folders.len(), 30);
    assert_eq!(running.unlisted_streams, [9]);
    assert!(!reasons(&running).contains("folder 2"), "{running:#?}");
    // A finished recording has none ready: a folder it does not know is damage.
    let (closed, numbers) = list(true);
    assert_eq!(numbers.len(), 32);
    assert!(closed.waiting_folders.is_empty());
    assert_eq!(closed.unlisted_streams.len(), 31);
    assert_eq!(closed.verdict, "not_complete");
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

/// The control flow of a recording and its outside inputs are told apart: a
/// recording whose streams are all whole is complete, and whether it holds
/// every input is the `inputs` verdict, with the marks counted by reason.
#[test]
fn a_complete_recording_can_hold_not_all_of_its_inputs() {
    let disk = Disk::new();
    let spec = |stream, bits, marks: &[u8]| {
        StreamSpec::new(stream, stream_with_marks(bits, marks), "ended")
    };
    // Every input held: coverage with bit 2, no mark.
    disk.write(&[spec(1, 7, &[]), spec(2, 7, &[])], true);
    let s = summary(&disk);
    assert!(s.complete, "{s:#?}");
    assert_eq!(s.inputs.state, "held", "{:#?}", s.inputs);
    assert!(s.inputs.held && s.inputs.reasons.is_empty());
    assert_eq!((s.inputs.streams, s.inputs.streams_held), (2, 2));

    // One stream marks values: the control flow is whole, the inputs are not,
    // and the counts of the streams add up by reason.
    disk.write(&[spec(1, 7, &[4, 1]), spec(2, 7, &[4, 9, 5])], true);
    let s = summary(&disk);
    assert!(s.complete && s.verdict == "complete", "{s:#?}");
    assert_eq!(s.inputs.state, "not_held");
    assert!(!s.inputs.held);
    assert_eq!(s.inputs.marked, 5);
    assert_eq!(
        s.inputs.marks_by_reason.to_array(),
        [1, 0, 0, 2, 1, 0, 0, 0, 1, 0]
    );
    assert_eq!((s.inputs.streams, s.inputs.streams_held), (2, 0));
    assert!(
        s.inputs.reasons.iter().any(|r| r.starts_with("stream 2: ")),
        "{:?}",
        s.inputs.reasons
    );

    // A stream without coverage bit 2 is not held either, and has no marks.
    disk.write(&[spec(1, 7, &[]), spec(2, 3, &[])], true);
    let s = summary(&disk);
    assert!(s.complete, "{s:#?}");
    assert_eq!(s.inputs.state, "not_held");
    assert_eq!((s.inputs.marked, s.inputs.streams_held), (0, 1));
}

/// Nothing is held that nothing says: a closed recording of no stream, a
/// recording still being written and a recording the manifest calls incomplete.
#[test]
fn inputs_of_a_recording_are_not_held_by_default() {
    let disk = Disk::new();
    disk.write(&[], true);
    let s = summary(&disk);
    assert_eq!(s.inputs.state, "not_held", "{s:#?}");
    disk.write(&[], false);
    assert_eq!(summary(&disk).inputs.state, "pending");
    // Open, with a stream that holds everything: the recorder may still add
    // a stream or a record, so it is not decided.
    disk.write(
        &[StreamSpec::new(1, stream_with_marks(7, &[]), "ended")],
        false,
    );
    let s = summary(&disk);
    assert_eq!(s.inputs.state, "pending", "{s:#?}");
    assert!(!s.inputs.held);
    // A reason the manifest lists could have lost an input record.
    let disk = Disk::new();
    let streams = serde_json::Value::Array(vec![disk.write_stream(&StreamSpec::new(
        1,
        stream_with_marks(7, &[]),
        "ended",
    ))]);
    disk.write_manifest_incomplete(streams, true, &["a producer gave up"]);
    let s = summary(&disk);
    assert_eq!(s.inputs.state, "not_held", "{s:#?}");
    assert!(
        s.inputs
            .reasons
            .iter()
            .any(|r| r.contains("may be missing")),
        "{:?}",
        s.inputs.reasons
    );
}
