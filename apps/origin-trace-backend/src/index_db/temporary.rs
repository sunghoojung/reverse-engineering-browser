//! The private folder of an index that cannot be beside its store (`open`).
//! It is removed with the index. A backend that was killed leaves it behind,
//! and it holds what the index held, so the next backend removes those that no
//! live process owns.
//!
//! The owner holds an exclusive lock on a file in the folder for as long as
//! the folder is in use, and the system drops the lock when the process ends,
//! however it ends. The file gets its name only once the lock is held, so a
//! file of that name that can be locked belongs to nobody. A folder without
//! one, as of a version that made none or of a process between the two steps,
//! says nothing about its owner and is left.
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{ErrorKind, Result},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use tempfile::TempDir;

const PREFIX: &str = "reb-evidence-index-";
const OWNED: &str = "owner.lock";
/// Everything a folder can hold, its lock last: a removal that is interrupted
/// leaves a folder that is found again.
const FILES: [&str; 6] = [
    "index.sqlite",
    "index.sqlite-wal",
    "index.sqlite-shm",
    "index.sqlite-journal",
    "owner.new",
    OWNED,
];

pub(super) struct Folder {
    /// Removed before the lock is dropped, as fields go in order.
    folder: TempDir,
    _owner: File,
}

impl Folder {
    pub(super) fn new() -> Result<Self> {
        Self::new_in(&std::env::temp_dir())
    }

    fn new_in(root: &Path) -> Result<Self> {
        let folder = tempfile::Builder::new().prefix(PREFIX).tempdir_in(root)?;
        fs::set_permissions(folder.path(), Permissions::from_mode(0o700))?;
        let named = folder.path().join("owner.new");
        let owner = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&named)?;
        // Without locks nobody could tell later that it is abandoned.
        if owner.try_lock().is_ok() {
            fs::rename(named, folder.path().join(OWNED))?;
        }
        Ok(Self {
            folder,
            _owner: owner,
        })
    }

    pub(super) fn index(&self) -> std::path::PathBuf {
        self.folder.path().join(FILES[0])
    }
}

/// Removes the folders that backends that ended left behind.
pub fn remove_abandoned() {
    remove_abandoned_in(&std::env::temp_dir());
}

fn remove_abandoned_in(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(PREFIX)
            && let Err(error) = remove_unowned(&entry.path())
        {
            eprintln!(
                "{}: an index a stopped backend left cannot be removed: {error}",
                entry.path().display()
            );
        }
    }
}

/// Removes `folder` if a process made it that is gone.
fn remove_unowned(folder: &Path) -> Result<()> {
    // The temporary folder can be shared with other users.
    let metadata = match folder.symlink_metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        metadata => metadata?,
    };
    if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
        return Ok(());
    }
    let named = folder.join(OWNED);
    let owner = match OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&named)
    {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        owner => owner?,
    };
    if owner.try_lock().is_err() {
        return Ok(());
    }
    // Another process may have removed the folder before the lock was free, and
    // a new one may have its name: this lock is then not the one in it.
    let (locked, held) = (owner.metadata()?, named.symlink_metadata());
    if !held.is_ok_and(|held| (held.dev(), held.ino()) == (locked.dev(), locked.ino())) {
        return Ok(());
    }
    for name in FILES {
        match fs::remove_file(folder.join(name)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    fs::remove_dir(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicBool, Ordering},
    };

    fn filled(root: &Path) -> Folder {
        let folder = Folder::new_in(root).unwrap();
        for name in &FILES[..4] {
            fs::write(folder.folder.path().join(name), b"rows").unwrap();
        }
        folder
    }

    /// What a killed process leaves: the folder as it was, and no lock.
    fn killed(folder: Folder) -> PathBuf {
        let path = folder.folder.path().to_owned();
        let Folder { folder, _owner } = folder;
        let _ = folder.keep();
        path
    }

    #[test]
    fn only_a_folder_whose_owner_is_gone_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let abandoned = [killed(filled(root.path())), killed(filled(root.path()))];
        // One of them lost files to a removal that was interrupted.
        fs::remove_file(abandoned[1].join(FILES[0])).unwrap();
        let live = filled(root.path());
        // Made by a version that locked nothing, or a moment ago.
        let unmarked = root.path().join("reb-evidence-index-older");
        fs::create_dir(&unmarked).unwrap();
        fs::write(unmarked.join(FILES[0]), b"rows").unwrap();
        // Not an index, whatever it is called.
        let other = root.path().join("reb-other-1");
        fs::create_dir(&other).unwrap();
        fs::write(other.join(OWNED), b"").unwrap();
        let link = root.path().join("reb-evidence-index-link");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        remove_abandoned_in(root.path());
        for path in &abandoned {
            assert!(!path.exists(), "{path:?}");
        }
        for name in &FILES[..4] {
            assert_eq!(fs::read(live.folder.path().join(name)).unwrap(), b"rows");
        }
        assert!(unmarked.join(FILES[0]).exists());
        assert!(other.join(OWNED).exists() && link.is_symlink());
        let path = live.folder.path().to_owned();
        drop(live);
        assert!(!path.exists(), "an index that is closed takes its folder");
    }

    /// Something else in the folder is nobody's to delete.
    #[test]
    fn a_file_that_is_no_index_stays() {
        let root = tempfile::tempdir().unwrap();
        let path = killed(filled(root.path()));
        fs::write(path.join("mine.txt"), b"mine").unwrap();
        assert!(remove_unowned(&path).is_err());
        assert_eq!(fs::read(path.join("mine.txt")).unwrap(), b"mine");
    }

    /// Many starts at once, while indexes are opened, used and closed: no
    /// folder goes while it is in use, from its first moment on.
    #[test]
    fn a_folder_in_use_is_never_removed() {
        let root = tempfile::tempdir().unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        remove_abandoned_in(root.path());
                    }
                });
            }
            let users: Vec<_> = (0..4)
                .map(|user| {
                    let root = root.path();
                    scope.spawn(move || {
                        for turn in 0..400 {
                            let folder = filled(root);
                            for name in FILES[..4].iter().chain([&OWNED]) {
                                assert!(folder.folder.path().join(name).exists(), "{name}");
                            }
                            if turn % 4 == user {
                                killed(folder);
                            }
                        }
                    })
                })
                .collect();
            let failed = users.into_iter().any(|user| user.join().is_err());
            done.store(true, Ordering::Relaxed);
            assert!(!failed);
        });
        remove_abandoned_in(root.path());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
