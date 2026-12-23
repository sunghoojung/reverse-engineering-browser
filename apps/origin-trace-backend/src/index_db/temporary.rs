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
//! says nothing about its owner. It is removed when it holds the files of an
//! index and nothing else, none of them changed for a day, and no process has
//! the index open, which SQLite's own locks on it tell.
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{ErrorKind, Result},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::{Duration, SystemTime},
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
/// Characters `tempfile` puts after the prefix.
const RANDOM: usize = 6;
/// How long a folder that names no owner is left alone.
const UNTOUCHED: Duration = Duration::from_secs(24 * 60 * 60);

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
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return remove_unmarked(folder, metadata.modified()?);
        }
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
    remove_files(folder)
}

/// Removes `folder`, which names no owner, if it is an index nobody uses.
/// Whatever does not say so clearly leaves it.
fn remove_unmarked(folder: &Path, mut changed: SystemTime) -> Result<()> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    if !name.strip_prefix(PREFIX).is_some_and(|random| {
        random.len() == RANDOM && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
    }) {
        return Ok(());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if !metadata.is_file() || !FILES.iter().any(|name| entry.file_name() == *name) {
            return Ok(());
        }
        changed = changed.max(metadata.modified()?);
        files.push(entry.path());
    }
    if !changed.elapsed().is_ok_and(|age| age >= UNTOUCHED) {
        return Ok(());
    }
    for file in files {
        if in_use(&file)? {
            return Ok(());
        }
    }
    remove_files(folder)
}

/// Whether another process holds a lock in `file`. One that has a database
/// open in SQLite's write-ahead mode holds a shared one in it, and one in its
/// `-shm` file, for as long as it is open.
fn in_use(file: &Path) -> Result<bool> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file)?;
    // The lock that nobody else may hold any of the file for, asked for and not
    // taken.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(lock.l_type != libc::F_UNLCK as libc::c_short)
}

fn remove_files(folder: &Path) -> Result<()> {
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
        // A child that another test starts has a copy of the file until it
        // runs, and would hold the lock on.
        _owner.unlock().unwrap();
        path
    }

    #[test]
    fn only_a_folder_whose_owner_is_gone_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let abandoned = [killed(filled(root.path())), killed(filled(root.path()))];
        // One of them lost files to a removal that was interrupted.
        fs::remove_file(abandoned[1].join(FILES[0])).unwrap();
        let live = filled(root.path());
        // A process may be about to name its lock.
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

    /// A folder as a version that named no owner left it, `age` ago.
    fn unmarked(root: &Path, name: &str, age: Duration) -> PathBuf {
        let folder = root.join(name);
        fs::create_dir(&folder).unwrap();
        let connection = rusqlite::Connection::open(folder.join(FILES[0])).unwrap();
        connection
            .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE rows(id INTEGER);")
            .unwrap();
        // A killed process leaves the write-ahead files; closing removes them.
        for name in &FILES[1..3] {
            fs::copy(folder.join(name), folder.join(format!("{name}.kept"))).unwrap();
        }
        drop(connection);
        for name in &FILES[1..3] {
            fs::rename(folder.join(format!("{name}.kept")), folder.join(name)).unwrap();
        }
        grown(&folder, age);
        folder
    }

    fn grown(folder: &Path, age: Duration) {
        let then = SystemTime::now() - age;
        for entry in fs::read_dir(folder).unwrap() {
            let file = OpenOptions::new().write(true).open(entry.unwrap().path());
            file.unwrap().set_modified(then).unwrap();
        }
        File::open(folder).unwrap().set_modified(then).unwrap();
    }

    const DAY: Duration = UNTOUCHED;

    /// Versions before the lock left folders that nothing removed.
    #[test]
    fn a_folder_without_a_lock_goes_once_it_is_a_day_old_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let old = |name: &str| unmarked(root.path(), name, 2 * DAY);
        let gone = old("reb-evidence-index-aB3dE6");
        // What a removal that was interrupted left of one.
        let half = old("reb-evidence-index-aB3dE7");
        fs::remove_file(half.join(FILES[0])).unwrap();
        grown(&half, 2 * DAY);
        let young = unmarked(root.path(), "reb-evidence-index-aB3dE8", DAY / 2);
        // Written to an hour ago by a process that is still at it.
        let written = old("reb-evidence-index-aB3dE9");
        let log = File::options().write(true).open(written.join(FILES[1]));
        log.unwrap()
            .set_modified(SystemTime::now() - DAY / 24)
            .unwrap();
        let named_otherwise = old("reb-evidence-index-mine");
        let holds_more = old("reb-evidence-index-aB3dF1");
        fs::write(holds_more.join("notes.txt"), b"mine").unwrap();
        grown(&holds_more, 2 * DAY);
        remove_abandoned_in(root.path());
        assert!(!gone.exists() && !half.exists());
        for kept in [young, written, named_otherwise, holds_more] {
            assert!(kept.join(FILES[0]).exists(), "{kept:?}");
        }
    }

    const HELD: &str = "REB_TEST_HOLDS_INDEX";

    /// The other process of the test below. SQLite's locks do not show in the
    /// process that holds them.
    #[test]
    #[ignore = "run by an_old_folder_another_process_has_open_stays"]
    fn holds_an_index_open() {
        let Some(path) = std::env::var_os(HELD) else {
            return;
        };
        let connection = rusqlite::Connection::open(path).unwrap();
        connection
            .query_row("SELECT count(*) FROM rows", [], |row| row.get::<_, i64>(0))
            .unwrap();
        println!("\nopen");
        // Until the test closes this end.
        let _ = std::io::stdin().read_line(&mut String::new());
    }

    #[test]
    fn an_old_folder_another_process_has_open_stays() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        let root = tempfile::tempdir().unwrap();
        let folder = unmarked(root.path(), "reb-evidence-index-aB3dE6", 2 * DAY);
        let mut holder = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("index_db::temporary::tests::holds_an_index_open")
            .env(HELD, folder.join(FILES[0]))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(holder.stdout.take().unwrap()).lines();
        assert!(said.any(|line| line.unwrap() == "open"));
        grown(&folder, 2 * DAY);
        remove_abandoned_in(root.path());
        assert!(folder.join(FILES[0]).exists());
        drop(holder.stdin.take());
        assert!(holder.wait().unwrap().success());
        grown(&folder, 2 * DAY);
        remove_abandoned_in(root.path());
        assert!(!folder.exists());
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
