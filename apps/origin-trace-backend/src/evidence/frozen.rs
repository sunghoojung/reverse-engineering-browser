//! Strict, cooperative stopped-store reads used only by metadata package export.
//! Configured roots may resolve symlinks once; every descendant is opened
//! relative to a pinned directory, without following a symlink.
use crate::error::{Code, Error, Result};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, OsStr},
    fs::{File, Metadata},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const GUARD_MARKER: &[u8] = b"REB_EVIDENCE_GUARD_V1\n";
pub fn unavailable() -> Error {
    Error::new(
        503,
        "The requested store lacks a supported safe evidence guard or source",
    )
    .with_code(Code::DependencyUnavailable)
}
pub fn changed() -> Error {
    Error::conflict("The evidence source changed during export")
}
pub fn limit() -> Error {
    Error::new(413, "The evidence export exceeds a resource limit").with_code(Code::ResourceLimit)
}
/// An export has no deadline; it stops only when its request goes away.
pub fn check(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        Err(Error::cancelled("The evidence export"))
    } else {
        Ok(())
    }
}
fn name(value: &OsStr) -> Result<CString> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(unavailable());
    }
    CString::new(bytes).map_err(|_| unavailable())
}
fn open_at(parent: &File, name: &CString, flags: i32) -> Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(unavailable());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn safe(metadata: &Metadata, directory: bool) -> bool {
    metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o022 == 0
        && if directory {
            metadata.is_dir()
        } else {
            metadata.is_file() && metadata.nlink() == 1
        }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}
impl Stamp {
    fn of(metadata: &Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.len(),
            mtime: metadata.mtime(),
            mtime_ns: metadata.mtime_nsec(),
            ctime: metadata.ctime(),
            ctime_ns: metadata.ctime_nsec(),
        }
    }
}
impl Stamp {
    /// The object rather than its contents. A directory's size and times
    /// move whenever an entry is added or removed, as the backend's own
    /// derived indexes are beside the stores; every file an export reads
    /// is pinned and verified on its own.
    fn same_object(&self, other: &Self) -> bool {
        (self.dev, self.ino) == (other.dev, other.ino)
    }
}
fn entry_stamp(directory: &File, name: &CString) -> Result<Stamp> {
    // Opening O_NONBLOCK before checking type cannot hang on a FIFO.
    let entry = open_at(directory, name, libc::O_RDONLY).map_err(|_| changed())?;
    Ok(Stamp::of(&entry.metadata().map_err(|_| changed())?))
}
fn entry_matches(directory: &File, name: &CString, stamp: Stamp) -> Result<()> {
    if entry_stamp(directory, name)? != stamp {
        return Err(changed());
    }
    Ok(())
}
pub struct Directory {
    file: File,
    stamp: Stamp,
    parent: File,
    name: CString,
    configured: Option<PathBuf>,
}
impl Directory {
    fn root(path: &Path) -> Result<Self> {
        let resolved = path.canonicalize().map_err(|_| unavailable())?;
        let parent_path = resolved.parent().ok_or_else(unavailable)?;
        let entry = name(resolved.file_name().ok_or_else(unavailable)?)?;
        use std::os::unix::fs::OpenOptionsExt;
        let parent = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(parent_path)
            .map_err(|_| unavailable())?;
        Self::open(parent, entry, Some(path.to_owned()))
    }
    fn open(parent: File, name: CString, configured: Option<PathBuf>) -> Result<Self> {
        let file = open_at(&parent, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let metadata = file.metadata().map_err(|_| unavailable())?;
        if !safe(&metadata, true) {
            return Err(unavailable());
        }
        Ok(Self {
            file,
            stamp: Stamp::of(&metadata),
            parent,
            name,
            configured,
        })
    }
    pub fn child(&self, basename: &str) -> Result<Self> {
        Self::open(
            self.file.try_clone().map_err(|_| unavailable())?,
            name(OsStr::new(basename))?,
            None,
        )
    }
    pub fn file(&self, basename: &str, writable: bool) -> Result<PinnedFile> {
        let name = name(OsStr::new(basename))?;
        let file = open_at(
            &self.file,
            &name,
            if writable {
                libc::O_RDWR
            } else {
                libc::O_RDONLY
            },
        )?;
        let metadata = file.metadata().map_err(|_| unavailable())?;
        if !safe(&metadata, false) {
            return Err(unavailable());
        }
        Ok(PinnedFile {
            file,
            stamp: Stamp::of(&metadata),
            parent: self.file.try_clone().map_err(|_| unavailable())?,
            name,
        })
    }
    pub fn verify(&self) -> Result<()> {
        let metadata = self.file.metadata().map_err(|_| changed())?;
        if !safe(&metadata, true) || !Stamp::of(&metadata).same_object(&self.stamp) {
            return Err(changed());
        }
        if !entry_stamp(&self.parent, &self.name)?.same_object(&self.stamp) {
            return Err(changed());
        }
        // Detect replacement of the configured root or a configured symlink
        // as well as its anchored entry. No evidence is read through it.
        if let Some(path) = &self.configured
            && !Stamp::of(&std::fs::metadata(path).map_err(|_| changed())?).same_object(&self.stamp)
        {
            return Err(changed());
        }
        Ok(())
    }
}
pub struct PinnedFile {
    file: File,
    stamp: Stamp,
    parent: File,
    name: CString,
}
impl PinnedFile {
    pub fn truncate(&self) -> Result<()> {
        self.verify()?;
        self.file.set_len(0).map_err(|_| unavailable())?;
        self.file.sync_all().map_err(|_| unavailable())?;
        Ok(())
    }
    pub fn verify(&self) -> Result<()> {
        let metadata = self.file.metadata().map_err(|_| changed())?;
        if !safe(&metadata, false) || Stamp::of(&metadata) != self.stamp {
            return Err(changed());
        }
        entry_matches(&self.parent, &self.name, self.stamp)
    }
    pub fn lines(
        &mut self,
        maximum: u64,
        max_line: usize,
        max_records: usize,
        cancelled: &AtomicBool,
        mut accept: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        check(cancelled)?;
        if self.stamp.size > maximum {
            return Err(limit());
        }
        let mut observed = Sha256::new();
        let (mut total, mut records) = (0u64, 0usize);
        {
            // Drop the buffer before the confirmation read so it cannot hide
            // a rewrite that landed while the first line was being accepted.
            let mut reader = BufReader::with_capacity(64 * 1024, &mut self.file);
            let mut line = Vec::with_capacity(max_line.min(8192));
            loop {
                check(cancelled)?;
                line.clear();
                let count = reader
                    .by_ref()
                    .take(max_line as u64 + 1)
                    .read_until(b'\n', &mut line)
                    .map_err(|_| unavailable())?;
                if count == 0 {
                    break;
                }
                observed.update(&line[..count]);
                total = total.checked_add(count as u64).ok_or_else(limit)?;
                if count > max_line || total > maximum {
                    return Err(limit());
                }
                if total > self.stamp.size {
                    return Err(changed());
                }
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                records = records.checked_add(1).ok_or_else(limit)?;
                if records > max_records {
                    return Err(limit());
                }
                check(cancelled)?;
                accept(&line)?;
            }
        }
        if total != self.stamp.size {
            return Err(changed());
        }
        check(cancelled)?;
        // Stamp change time does not move for every same-size rewrite. A
        // second read catches bytes that no longer match what was consumed.
        self.file.seek(SeekFrom::Start(0)).map_err(|_| changed())?;
        let mut confirm = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut seen = 0u64;
        loop {
            check(cancelled)?;
            let count = self.file.read(&mut buffer).map_err(|_| unavailable())?;
            if count == 0 {
                break;
            }
            seen = seen.checked_add(count as u64).ok_or_else(limit)?;
            if seen > self.stamp.size {
                return Err(changed());
            }
            confirm.update(&buffer[..count]);
        }
        if seen != total || confirm.finalize() != observed.finalize() {
            return Err(changed());
        }
        check(cancelled)?;
        self.verify()
    }
    /// Hashes a blob of any size in 64 KiB blocks, stopping between
    /// blocks once `cancelled` is set.
    pub fn hash(
        &mut self,
        expected: u64,
        expected_hash: &str,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        check(cancelled)?;
        if self.stamp.size != expected {
            return Err(Error::protocol(
                "The selected artifact byte count or hash is inconsistent",
            ));
        }
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            check(cancelled)?;
            let count = self.file.read(&mut buffer).map_err(|_| unavailable())?;
            if count == 0 {
                break;
            }
            total = total.checked_add(count as u64).ok_or_else(limit)?;
            if total > expected {
                return Err(changed());
            }
            hash.update(&buffer[..count]);
        }
        self.verify()?;
        check(cancelled)?;
        if total != expected || hex::encode(hash.finalize()) != expected_hash {
            return Err(Error::protocol(
                "The selected artifact byte count or hash is inconsistent",
            ));
        }
        Ok(())
    }
}
/// The held flock coordinates updated REB writers only. Kernel filesystem
/// reads can still block; cancellation is cooperative, not a hard kill.
pub struct Store {
    pub root: Directory,
    guard: PinnedFile,
}
impl Drop for Store {
    fn drop(&mut self) {
        // A concurrent fork can briefly inherit CLOEXEC descriptors before
        // exec. Explicitly release this owner's open-file-description lease
        // rather than making another request depend on that helper's exec.
        unsafe {
            libc::flock(self.guard.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
impl Store {
    pub fn event(path: &Path, exclusive: bool) -> Result<(Self, String)> {
        let basename = path
            .file_name()
            .ok_or_else(unavailable)?
            .to_str()
            .ok_or_else(unavailable)?
            .to_owned();
        let root = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Ok((
            Self::acquire(root, &format!("{basename}.reb-lock-v1"), exclusive)?,
            basename,
        ))
    }
    pub fn artifacts(path: &Path) -> Result<Self> {
        Self::acquire(path, "evidence.reb-lock-v1", false)
    }
    fn acquire(path: &Path, guard_name: &str, exclusive: bool) -> Result<Self> {
        let root = Directory::root(path)?;
        let mut guard = root.file(guard_name, false)?;
        if guard.file.metadata().map_err(|_| unavailable())?.mode() & 0o777 != 0o600
            || guard.stamp.size != GUARD_MARKER.len() as u64
        {
            return Err(unavailable());
        }
        let mode = if exclusive {
            libc::LOCK_EX
        } else {
            libc::LOCK_SH
        };
        if unsafe { libc::flock(guard.file.as_raw_fd(), mode | libc::LOCK_NB) } != 0 {
            let errno = std::io::Error::last_os_error().raw_os_error();
            return Err(
                if errno == Some(libc::EWOULDBLOCK) || errno == Some(libc::EAGAIN) {
                    Error::conflict(
                        "Stop the relevant evidence writer before exporting or clearing evidence",
                    )
                } else {
                    unavailable()
                },
            );
        }
        let mut marker = [0u8; GUARD_MARKER.len()];
        guard
            .file
            .read_exact(&mut marker)
            .map_err(|_| unavailable())?;
        if marker != GUARD_MARKER {
            return Err(unavailable());
        }
        let store = Self { root, guard };
        store.verify()?;
        Ok(store)
    }
    pub fn verify(&self) -> Result<()> {
        self.guard.verify()?;
        self.root.verify()
    }
}
