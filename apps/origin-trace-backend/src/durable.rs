use crate::error::{Error, Result};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

/// A file as a message names it: with its folder, and no more of the path.
pub(crate) fn short(path: &Path) -> PathBuf {
    let parts: Vec<_> = path.iter().rev().take(2).collect();
    parts.into_iter().rev().collect()
}

/// `error` of a change to `path` or its folder, which was not `done` (written
/// or removed), with what to do.
pub(crate) fn refused(path: &Path, done: &str, error: std::io::Error) -> Error {
    // Not every error's own words: one of a temporary file names its path.
    let why = match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            "the disk is full. Free disk space, then repeat the call.".to_owned()
        }
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            "permission denied. Give your user write access to the file and its folder, then repeat the call."
                .to_owned()
        }
        ErrorKind::IsADirectory | ErrorKind::NotADirectory => {
            "a folder is where the file goes, or a file where its folder is. Move it aside, then repeat the call."
                .to_owned()
        }
        _ => format!("{error}. Repeat the call."),
    };
    Error::storage(format!(
        "{} could not be {done}: {why}",
        short(path).display()
    ))
}

/// Why nothing can be written in `folder`, or in the nearest one above it that
/// exists, when that is for good: it is read-only, or not this user's to write.
pub(crate) fn read_only(folder: &Path) -> Option<std::io::Error> {
    let folder = folder.ancestors().find(|folder| folder.is_dir())?;
    tempfile::tempfile_in(folder).err().filter(is_read_only)
}

pub(crate) fn is_read_only(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
    )
}

pub fn read_private(path: &Path, maximum: usize) -> Result<Option<Vec<u8>>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(Error::bad(format!(
                "{} cannot be read: permission denied",
                short(path).display()
            )));
        }
        Err(_) => return Err(Error::bad("Store must be a regular file")),
    };
    if !file.metadata()?.is_file() {
        return Err(Error::bad("Store must be a regular file"));
    }
    let mut bytes = Vec::new();
    file.take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(Error::bad("Store exceeds its byte limit"));
    }
    Ok(Some(bytes))
}
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_private_from(path, &mut &bytes[..])
}

/// As `write_private`, copying from `source`, so a document larger than
/// memory is published whole.
pub fn write_private_from(path: &Path, source: &mut dyn Read) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let write = |source: &mut dyn Read| -> std::io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        std::io::copy(source, &mut temporary)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path)?;
        Ok(())
    };
    write(source).map_err(|error| refused(path, "written", error))?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

/// Publish complete private CLI bytes without replacing any existing entry.
pub fn write_private_noclobber(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut output = NoclobberFile::new(path)?;
    output.file().write_all(bytes)?;
    output.persist()
}

/// A private file written in the destination directory and published at
/// `path` only if no entry exists there, so a CLI output of any size is
/// streamed in place and never replaces anything.
pub struct NoclobberFile {
    temporary: tempfile::NamedTempFile,
    path: std::path::PathBuf,
}
impl NoclobberFile {
    pub fn new(path: &Path) -> Result<Self> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temporary = tempfile::NamedTempFile::new_in(parent)?;
        #[cfg(unix)]
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            temporary,
            path: path.to_owned(),
        })
    }
    pub fn file(&mut self) -> &mut File {
        self.temporary.as_file_mut()
    }
    pub fn persist(self) -> Result<()> {
        self.temporary.as_file().sync_all()?;
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_owned();
        self.temporary
            .persist_noclobber(&self.path)
            .map_err(|e| Error::from(e.error))?;
        File::open(parent)?.sync_all()?;
        Ok(())
    }
}
