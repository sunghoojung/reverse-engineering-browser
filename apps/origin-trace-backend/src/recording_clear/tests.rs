use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::io::AsRawFd;

fn private(path: &Path) {
    let mode = if path.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A folder as the recorder leaves one: streams, chunk files, a manifest.
fn recording(root: &Path) -> std::path::PathBuf {
    let directory = root.join("recording");
    fs::create_dir(&directory).unwrap();
    private(&directory);
    for name in ["streams", "streams/1", "rings"] {
        fs::create_dir(directory.join(name)).unwrap();
        private(&directory.join(name));
    }
    for (name, size) in [
        ("manifest.json", 100),
        ("recorder.lock", 0),
        ("streams/1/0.rebr", 5000),
        ("streams/1/1.rebr", 3000),
    ] {
        fs::write(directory.join(name), vec![7u8; size]).unwrap();
        private(&directory.join(name));
    }
    directory
}

#[test]
fn a_recording_is_removed_and_counted_once_no_recorder_holds_it() {
    let root = tempfile::tempdir().unwrap();
    let directory = recording(root.path());
    let removed = clear(&directory).unwrap().unwrap();
    assert_eq!(
        removed,
        Removed {
            files: 4,
            bytes: 100 + 5000 + 3000
        }
    );
    assert!(!directory.exists());
    // Clearing again finds nothing, which is not an error.
    assert_eq!(clear(&directory).unwrap(), None);
}

#[test]
fn a_recorder_that_holds_the_lock_keeps_the_recording() {
    let root = tempfile::tempdir().unwrap();
    let directory = recording(root.path());
    let holder = fs::File::open(directory.join(LOCK_NAME)).unwrap();
    assert_eq!(
        unsafe { libc::flock(holder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let error = clear(&directory).unwrap_err();
    assert_eq!(error.status, 409);
    assert!(error.message.contains("recorder is still storing"));
    assert!(
        directory.join("streams/1/0.rebr").exists(),
        "nothing was removed"
    );
    // The kernel frees the lock when its holder goes, however it went.
    drop(holder);
    assert!(clear(&directory).unwrap().is_some());
}

#[test]
fn a_link_or_a_foreign_looking_entry_stops_the_clear_before_it_removes_anything() {
    let root = tempfile::tempdir().unwrap();
    let directory = recording(root.path());
    let outside = root.path().join("outside.txt");
    fs::write(&outside, b"not a recording").unwrap();
    symlink(&outside, directory.join("streams/1/2.rebr")).unwrap();
    let error = clear(&directory).unwrap_err();
    assert_eq!(error.status, 409);
    assert!(directory.join("manifest.json").exists());
    assert!(directory.join("streams/1/0.rebr").exists());
    assert!(outside.exists());
    fs::remove_file(directory.join("streams/1/2.rebr")).unwrap();
    // A file others can read is not a private recording file.
    fs::set_permissions(
        directory.join("manifest.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(clear(&directory).unwrap_err().status, 409);
    assert!(directory.join("streams/1/0.rebr").exists());
}

#[test]
fn the_folder_itself_must_be_a_private_folder_not_a_link() {
    let root = tempfile::tempdir().unwrap();
    let target = recording(root.path());
    let link = root.path().join("linked");
    symlink(&target, &link).unwrap();
    assert_eq!(clear(&link).unwrap_err().status, 409);
    assert!(target.join("manifest.json").exists());
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(clear(&target).unwrap_err().status, 409);
    assert!(target.join("manifest.json").exists());
}
