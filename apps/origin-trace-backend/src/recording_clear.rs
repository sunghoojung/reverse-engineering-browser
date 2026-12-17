//! Removes a complete recording's folder when the capture is cleared.
//!
//! The recording (`session/recording/`, protocol/native-recording-stream-v1.md)
//! holds page source, Wasm bytes and every step the page's code took, so SAFETY.md
//! promises that `capture clear` removes it. A running recorder holds a lock on
//! `recorder.lock` in the folder for as long as it lives, and the kernel releases
//! it however the recorder ends: a clear that finds the lock held refuses and
//! removes nothing. The folder and everything in it must be this user's, private
//! and free of symbolic links before the first file goes.

use crate::error::{Code, Error, Result};
use serde_json::{Value, json};
use std::path::Path;

/// What a clear removed from a recording folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Removed {
    pub files: u64,
    pub bytes: u64,
}

impl Removed {
    pub fn to_json(self) -> Value {
        json!({"files": self.files, "bytes": self.bytes})
    }
}

/// The lock file a running recorder holds (`kRecorderLockName` in
/// include/reb/recording_format.hpp).
pub const LOCK_NAME: &str = "recorder.lock";

fn refuse(message: String) -> Error {
    Error::conflict(message).with_code(Code::StateConflict)
}

/// Removes the recording folder `directory`. `Ok(None)` when there is none.
/// Nothing is removed unless the whole folder passes the checks.
#[cfg(unix)]
pub fn clear(directory: &Path) -> Result<Option<Removed>> {
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::os::unix::io::AsRawFd;

    let own = |metadata: &fs::Metadata| {
        // SAFETY: geteuid has no preconditions.
        metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0
    };
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::new(
                500,
                format!("Cannot read the recording folder: {error}"),
            ));
        }
    };
    if !metadata.file_type().is_dir() || !own(&metadata) {
        return Err(refuse(format!(
            "The recording folder {} is not a private folder of this user, so it was not removed. Nothing was cleared.",
            directory.display()
        )));
    }
    // A running recorder holds the lock; this keeps a new one out until the
    // folder is gone.
    let lock_path = directory.join(LOCK_NAME);
    let lock = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)
    {
        Ok(file) => Some(file),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(refuse(format!(
                "The recorder lock {} cannot be checked ({error}), so the recording was not removed. Nothing was cleared.",
                lock_path.display()
            )));
        }
    };
    if let Some(file) = &lock {
        // SAFETY: the descriptor belongs to `file`, which outlives the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(refuse(
                "A recorder is still storing this session's recording and holds its folder until the session ends, so the recording was not removed. Nothing was cleared."
                    .into(),
            ));
        }
    }
    let mut removed = Removed::default();
    survey(directory, &own, &mut removed, 0)?;
    fs::remove_dir_all(directory).map_err(|error| {
        Error::new(
            500,
            format!(
                "The recording folder could not be removed ({error}). Clear again to finish; nothing else was cleared."
            ),
        )
    })?;
    drop(lock);
    Ok(Some(removed))
}

#[cfg(unix)]
fn survey(
    directory: &Path,
    own: &impl Fn(&std::fs::Metadata) -> bool,
    removed: &mut Removed,
    depth: usize,
) -> Result<()> {
    // A recording is a folder of streams of chunk files: a few levels.
    if depth > 8 {
        return Err(refuse(format!(
            "The recording folder {} nests deeper than a recording does, so it was not removed. Nothing was cleared.",
            directory.display()
        )));
    }
    let entries = std::fs::read_dir(directory)
        .map_err(|error| Error::new(500, format!("Cannot read the recording folder: {error}")))?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            Error::new(500, format!("Cannot read the recording folder: {error}"))
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            Error::new(500, format!("Cannot read the recording folder: {error}"))
        })?;
        let kind = metadata.file_type();
        if kind.is_symlink() || !own(&metadata) || !(kind.is_dir() || kind.is_file()) {
            return Err(refuse(format!(
                "{} in the recording folder is a link, another user's or not private, so the recording was not removed. Nothing was cleared.",
                path.display()
            )));
        }
        if kind.is_dir() {
            survey(&path, own, removed, depth + 1)?;
        } else {
            use std::os::unix::fs::MetadataExt;
            removed.files += 1;
            removed.bytes += metadata.size();
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn clear(_directory: &Path) -> Result<Option<Removed>> {
    Err(
        Error::new(503, "Safe recording clear is unsupported on this platform")
            .with_code(Code::DependencyUnavailable),
    )
}

#[cfg(all(test, unix))]
mod tests;
