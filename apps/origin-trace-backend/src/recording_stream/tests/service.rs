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

#[cfg(unix)]
#[test]
fn clear_removes_the_recording_and_its_index_and_never_follows_a_link() {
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
    service.clear(disk.session()).unwrap();
    assert!(!disk.session().join("recording").exists());
    assert!(!index.exists());
    // Clearing what is not there is not an error.
    service.clear(disk.session()).unwrap();
    // A link in place of the folder is removed and its target is kept.
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("keep.txt"), b"mine").unwrap();
    symlink(elsewhere.path(), disk.session().join("recording")).unwrap();
    symlink(elsewhere.path(), disk.session().join("recording-index")).unwrap();
    service.clear(disk.session()).unwrap();
    assert!(
        std::fs::symlink_metadata(disk.session().join("recording")).is_err(),
        "the link is gone"
    );
    assert!(std::fs::symlink_metadata(disk.session().join("recording-index")).is_err());
    assert_eq!(
        std::fs::read(elsewhere.path().join("keep.txt")).unwrap(),
        b"mine"
    );
}
