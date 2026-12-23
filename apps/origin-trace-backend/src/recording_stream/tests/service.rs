//! The service the app holds: a listing of every stream with its verdict, a
//! worker that indexes without being asked, and `clear`, which removes the
//! recording and its index and nothing a link points to.
use super::{
    files::{Disk, StreamSpec},
    reader::looped,
};
use crate::recording_stream::service::Service;
use std::time::{Duration, Instant};

fn wait_until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "the worker did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_session_lists_its_streams_and_the_worker_indexes_them() {
    let (words, _) = looped(3, 2);
    let mut damaged = words.clone();
    // A stream whose first word is no `stream_begin`.
    damaged[0] = 7;
    let disk = Disk::new();
    disk.write(
        &[
            StreamSpec::new(1, words, "ended"),
            StreamSpec::new(2, damaged, "ended"),
        ],
        true,
    );
    let service = Service::new();
    // Nothing is indexed yet: the listing says so and does not wait.
    let first = service.list(disk.session()).unwrap().unwrap().streams;
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].stream, 1);
    assert_eq!(first[1].stream, 2);
    wait_until(|| {
        service.list(disk.session()).unwrap().unwrap().streams[0]
            .verdict
            .as_ref()
            .is_some_and(|v| v.verdict != "pending")
    });
    let listed = service.list(disk.session()).unwrap().unwrap().streams;
    let whole = listed[0].verdict.as_ref().unwrap();
    assert!(whole.whole, "{whole:#?}");
    assert!(listed[0].progress.as_ref().unwrap().complete);
    assert_eq!(listed[0].state, "ended");
    assert_eq!(listed[0].process_id, Some(501));
    wait_until(|| {
        service.list(disk.session()).unwrap().unwrap().streams[1]
            .verdict
            .as_ref()
            .is_some_and(|v| v.verdict != "pending")
    });
    let listed = service.list(disk.session()).unwrap().unwrap().streams;
    let broken = listed[1].verdict.as_ref().unwrap();
    assert!(
        !broken.whole && broken.verdict == "not_whole",
        "{broken:#?}"
    );
    assert_eq!(broken.first_failure.as_ref().unwrap().condition, 3);
    // The index of each stream is a private file beside the recording.
    assert!(disk.session().join("recording-index/1.sqlite").is_file());
    // A session with no recording has no listing.
    let empty = tempfile::tempdir().unwrap();
    assert!(service.list(empty.path()).unwrap().is_none());
}

/// The folders a recorder prepared for threads that never started are no
/// streams and cost nothing, while a stream that goes on is followed.
#[test]
fn the_worker_rests_until_a_stream_has_news() {
    let (words, _) = looped(3, 2);
    let part = words.len() / 2;
    let disk = Disk::new();
    let write = |words: &[u64]| {
        let mut spec = StreamSpec::new(1, words.to_vec(), "writing");
        spec.open_chunk = true;
        disk.write(&[spec], false);
    };
    write(&words[..part]);
    for folder in 2..=40 {
        std::fs::create_dir_all(
            disk.session()
                .join("recording/streams")
                .join(folder.to_string()),
        )
        .unwrap();
    }
    let service = Service::new();
    let listing = service.list(disk.session()).unwrap().unwrap();
    assert_eq!(listing.streams.len(), 1);
    assert_eq!(listing.recording.waiting_folders.len(), 39);
    let reader = service.reader(disk.session(), 1).unwrap();
    let indexed = || reader.progress().unwrap().indexed_words;
    wait_until(|| indexed() > 0);
    // At rest: no slice is worked for two seconds, five looks at the manifest.
    let mut before = u64::MAX;
    wait_until(|| {
        std::thread::sleep(Duration::from_secs(2));
        service.slices() == std::mem::replace(&mut before, service.slices())
    });
    let half = indexed();
    // The recorder stores more and says so: nobody has to ask.
    write(&words);
    wait_until(|| indexed() > half);
    assert!(
        service.slices() - before < 10,
        "the empty folders were worked on again"
    );
}

#[cfg(unix)]
#[test]
fn clear_derived_removes_the_index_and_the_replays_and_never_follows_a_link() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (words, _) = looped(3, 1);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let service = Service::new();
    service
        .reader(disk.session(), 1)
        .unwrap()
        .build(None)
        .unwrap();
    let index = disk.session().join("recording-index");
    assert!(index.is_dir());
    // The index folder and its files are user-only.
    assert_eq!(
        std::fs::metadata(&index).unwrap().permissions().mode() & 0o077,
        0
    );
    for entry in std::fs::read_dir(&index).unwrap() {
        let mode = entry.unwrap().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "an index file is user-only");
    }
    let replays = disk.session().join("recording-replays");
    std::fs::create_dir_all(replays.join("1/recording/streams/1")).unwrap();
    std::fs::write(replays.join("1/values.jsonl"), b"{}\n").unwrap();
    service.clear_derived(disk.session()).unwrap();
    assert!(!index.exists());
    assert!(!replays.exists());
    // The recording has checks of its own before it goes (`recording_clear`),
    // so clearing the index never takes it away.
    assert!(disk.session().join("recording/manifest.json").is_file());
    // Clearing what is not there is not an error.
    service.clear_derived(disk.session()).unwrap();
    // A reader opened again for the recording that is still there indexes it
    // anew.
    service
        .reader(disk.session(), 1)
        .unwrap()
        .build(None)
        .unwrap();
    assert!(index.join("1.sqlite").is_file());
    // A link in place of the folder is removed and its target is kept.
    service.clear_derived(disk.session()).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("keep.txt"), b"mine").unwrap();
    symlink(elsewhere.path(), &index).unwrap();
    symlink(elsewhere.path(), &replays).unwrap();
    service.clear_derived(disk.session()).unwrap();
    assert!(std::fs::symlink_metadata(&index).is_err());
    assert!(std::fs::symlink_metadata(&replays).is_err());
    assert_eq!(
        std::fs::read(elsewhere.path().join("keep.txt")).unwrap(),
        b"mine"
    );
}

#[cfg(unix)]
#[test]
fn a_reader_opened_after_the_recording_is_gone_leaves_no_index() {
    // The order of a capture clear: the recording goes, then the index. A
    // request that asks for a reader in between, or after, finds no recording
    // and makes no index folder for one.
    let (words, _) = looped(3, 1);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let service = Service::new();
    std::fs::remove_dir_all(disk.session().join("recording")).unwrap();
    assert!(service.reader(disk.session(), 1).is_err());
    assert!(service.list(disk.session()).unwrap().is_none());
    assert!(!disk.session().join("recording-index").exists());
    service.clear_derived(disk.session()).unwrap();
    assert!(service.reader(disk.session(), 1).is_err());
    assert!(!disk.session().join("recording-index").exists());
}

/// Blob numbers count up in each stream on its own, so two streams give the
/// same number to different code. The service decodes them all.
#[test]
fn streams_that_number_their_blobs_alike_are_each_decoded_with_their_own_code() {
    use super::{
        asm::Asm,
        js_ref::{JI::*, func, i},
        reference::{NO_CALLER, World},
    };
    let javascript = |ins| {
        let mut w = World::new();
        let f = w.define_js(vec![func(ins)])[0];
        let _ = w.js_call(f, 2, NO_CALLER, 1);
        w.finish().0
    };
    let wasm = |body: Asm| {
        let mut w = World::new();
        let module = w.module(0, &[body], 0);
        let instance = w.instance(module, Vec::new());
        let _ = w.call_export(instance, 0);
        w.finish().0
    };
    let straight = javascript(vec![i(Ldar(0)), i(Return)]);
    let branching = javascript(vec![
        i(Ldar(0)),
        i(JumpIfFalse(0)),
        i(Inc),
        i(Label(0)),
        i(Return),
    ]);
    let plain = wasm(Asm::new().const_(1).drop_());
    let looping = wasm(
        Asm::new()
            .const_(3)
            .lset(0)
            .loop_()
            .lget(0)
            .const_(1)
            .sub()
            .lset(0)
            .lget(0)
            .br_if(0)
            .end(),
    );
    let disk = Disk::new();
    disk.write(
        &[
            StreamSpec::new(1, straight, "ended"),
            StreamSpec::new(2, branching, "ended"),
            StreamSpec::new(3, plain, "ended"),
            StreamSpec::new(4, looping, "ended"),
        ],
        true,
    );
    let service = Service::new();
    for stream in 1..=4 {
        let reader = service.reader(disk.session(), stream).unwrap();
        reader.build(None).unwrap();
        let verdict = reader.verdict(None).unwrap();
        assert!(verdict.whole, "stream {stream}: {verdict:#?}");
    }
}
