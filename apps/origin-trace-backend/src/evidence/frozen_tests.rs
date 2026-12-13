use super::frozen::*;
use std::{
    fs,
    io::Write,
    os::{
        fd::AsRawFd,
        unix::fs::{PermissionsExt, symlink},
    },
    sync::{Arc, Barrier, atomic::AtomicBool},
};

fn store() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("events.jsonl"), b"one\ntwo\n").unwrap();
    let guard = root.path().join("events.jsonl.reb-lock-v1");
    fs::write(&guard, GUARD_MARKER).unwrap();
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o600)).unwrap();
    root
}
#[test]
fn frozen_read_leases_are_shared_and_clear_is_exclusive() {
    let root = store();
    let path = root.path().join("events.jsonl");
    let (first, _) = Store::event(&path, false).unwrap();
    let (second, _) = Store::event(&path, false).unwrap();
    assert_eq!(Store::event(&path, true).err().unwrap().status, 409);
    assert_eq!(
        super::clear_stores(std::slice::from_ref(&path))
            .unwrap_err()
            .status,
        409
    );
    assert_eq!(fs::read(&path).unwrap(), b"one\ntwo\n");
    drop(first);
    drop(second);
    let (exclusive, _) = Store::event(&path, true).unwrap();
    assert_eq!(Store::event(&path, false).err().unwrap().status, 409);
    drop(exclusive);
    super::clear_stores(std::slice::from_ref(&path)).unwrap();
    assert!(fs::read(path).unwrap().is_empty());
}
#[test]
fn frozen_guards_and_descendants_fail_closed() {
    let root = store();
    let path = root.path().join("events.jsonl");
    let guard = root.path().join("events.jsonl.reb-lock-v1");
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(Store::event(&path, false).err().unwrap().status, 503);
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&guard, root.path().join("guard-link")).unwrap();
    assert_eq!(Store::event(&path, false).err().unwrap().status, 503);
    fs::remove_file(root.path().join("guard-link")).unwrap();
    fs::remove_file(&guard).unwrap();
    symlink(&path, &guard).unwrap();
    assert_eq!(Store::event(&path, false).err().unwrap().status, 503);
    fs::remove_file(&guard).unwrap();
    assert_eq!(Store::event(&path, false).err().unwrap().status, 503);
    fs::write(&guard, GUARD_MARKER).unwrap();
    fs::set_permissions(&guard, fs::Permissions::from_mode(0o600)).unwrap();
    let (store, basename) = Store::event(&path, false).unwrap();
    fs::remove_file(&path).unwrap();
    symlink("/dev/null", &path).unwrap();
    assert_eq!(store.root.file(&basename, false).err().unwrap().status, 503);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(store.root.file(&basename, false).err().unwrap().status, 503);
    fs::remove_dir(&path).unwrap();
    let cpath = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    assert_eq!(store.root.file(&basename, false).err().unwrap().status, 503);
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"regular").unwrap();
    fs::hard_link(&path, root.path().join("hard")).unwrap();
    assert_eq!(store.root.file(&basename, false).err().unwrap().status, 503);
}
#[test]
fn frozen_barriers_detect_noncooperating_changes_and_preserve_supported_writer_exclusion() {
    for mutation in [
        "append",
        "replace",
        "truncate",
        "same_size",
        "replace_guard",
        "replace_root",
    ] {
        let root = store();
        let path = root.path().join("events.jsonl");
        let (store, basename) = Store::event(&path, false).unwrap();
        let mut file = store.root.file(&basename, false).unwrap();
        let ready = Arc::new(Barrier::new(2));
        let finish = Arc::new(Barrier::new(2));
        let ready_child = ready.clone();
        let finish_child = finish.clone();
        let path_child = path.clone();
        let root_path = root.path().to_owned();
        let child = std::thread::spawn(move || {
            ready_child.wait();
            let guard = fs::File::open(root_path.join("events.jsonl.reb-lock-v1")).unwrap();
            assert_ne!(
                unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                0
            );
            match mutation {
                "append" => {
                    fs::OpenOptions::new()
                        .append(true)
                        .open(&path_child)
                        .unwrap()
                        .write_all(b"three\n")
                        .unwrap();
                }
                "replace" => {
                    fs::write(root_path.join("new"), b"one\ntwo\n").unwrap();
                    fs::rename(root_path.join("new"), &path_child).unwrap();
                }
                "truncate" => {
                    fs::File::create(&path_child).unwrap();
                }
                "same_size" => {
                    let old = fs::metadata(&path_child).unwrap().modified().unwrap();
                    fs::write(&path_child, b"red\nblu\n").unwrap();
                    fs::File::open(&path_child)
                        .unwrap()
                        .set_times(fs::FileTimes::new().set_modified(old))
                        .unwrap();
                }
                "replace_guard" => {
                    fs::write(root_path.join("new"), GUARD_MARKER).unwrap();
                    fs::rename(
                        root_path.join("new"),
                        root_path.join("events.jsonl.reb-lock-v1"),
                    )
                    .unwrap();
                }
                "replace_root" => {
                    let old = root_path.with_extension("old");
                    fs::rename(&root_path, &old).unwrap();
                    fs::create_dir(&root_path).unwrap();
                    fs::write(root_path.join("old-root-location"), old.to_str().unwrap()).unwrap();
                }
                _ => unreachable!(),
            }
            finish_child.wait();
        });
        let mut first = true;
        let read = file.lines(1024, 128, 20, &AtomicBool::new(false), |_| {
            if first {
                first = false;
                ready.wait();
                finish.wait();
            }
            Ok(())
        });
        child.join().unwrap();
        let result = read.and_then(|_| store.verify());
        assert_eq!(result.unwrap_err().status, 409, "{mutation}");
        if mutation == "replace_root" {
            let old = fs::read_to_string(root.path().join("old-root-location")).unwrap();
            fs::remove_dir_all(old).unwrap();
        }
    }
}
#[test]
fn frozen_reads_survive_a_derived_index_appearing_beside_the_store() {
    let root = store();
    let path = root.path().join("events.jsonl");
    let (store, basename) = Store::event(&path, false).unwrap();
    let mut file = store.root.file(&basename, false).unwrap();
    let mut lines = 0;
    file.lines(1024, 128, 20, &AtomicBool::new(false), |_| {
        // As the backend's index timers do, mid-read.
        if lines == 0 {
            fs::write(root.path().join("events.jsonl.events-v1"), b"index").unwrap();
            fs::write(root.path().join("events.jsonl.events-v1-wal"), b"").unwrap();
            fs::remove_file(root.path().join("events.jsonl.events-v1-wal")).unwrap();
        }
        lines += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(lines, 2);
    store.verify().unwrap();
    file.verify().unwrap();
}
#[test]
fn frozen_rows_hashes_and_cancellation_are_bounded() {
    use sha2::{Digest, Sha256};
    let root = store();
    let path = root.path().join("events.jsonl");
    let (store, basename) = Store::event(&path, false).unwrap();
    for (max, line, records, status) in [
        (7, 10, 10, 413),
        (8, 3, 10, 413),
        (8, 4, 1, 413),
        (8, 4, 2, 200),
    ] {
        let mut file = store.root.file(&basename, false).unwrap();
        let result = file.lines(max, line, records, &AtomicBool::new(false), |_| Ok(()));
        assert_eq!(result.map(|_| 200).unwrap_or_else(|e| e.status), status);
    }
    let mut file = store.root.file(&basename, false).unwrap();
    assert_eq!(
        file.lines(8, 4, 2, &AtomicBool::new(true), |_| Ok(()))
            .unwrap_err()
            .status,
        499
    );
    let hash = hex::encode(Sha256::digest(b"one\ntwo\n"));
    let mut file = store.root.file(&basename, false).unwrap();
    file.hash(8, &hash, &AtomicBool::new(false)).unwrap();
    let mut file = store.root.file(&basename, false).unwrap();
    assert_eq!(
        file.hash(7, &hash, &AtomicBool::new(false))
            .unwrap_err()
            .status,
        422
    );
    let mut file = store.root.file(&basename, false).unwrap();
    assert_eq!(
        file.hash(8, &"0".repeat(64), &AtomicBool::new(false))
            .unwrap_err()
            .status,
        422
    );
    // A blob past the 16 MiB that used to be refused hashes whole.
    let large = vec![7u8; (16 << 20) + 1];
    fs::write(root.path().join("large.bin"), &large).unwrap();
    let mut file = store.root.file("large.bin", false).unwrap();
    file.hash(
        large.len() as u64,
        &hex::encode(Sha256::digest(&large)),
        &AtomicBool::new(false),
    )
    .unwrap();
}
