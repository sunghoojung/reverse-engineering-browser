//! Opening an index, and where it is kept. It belongs beside its store, so
//! that a session is indexed once. A folder nobody can write, or a disk that
//! is full, must not make the evidence unreadable, so the index then goes to a
//! private temporary folder, and to memory when that cannot hold it either, as
//! on a machine whose only disk is full.
use super::{CACHE_KIB, META, drop_tables, health, health::Cause, new_epoch, remove, sidecar_path};
use crate::error::{Code, Error, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// An open index.
pub(super) struct Opened {
    pub(super) connection: Connection,
    /// The index was found on disk rather than made here.
    pub(super) reopened: bool,
    pub(super) place: Place,
}

pub(super) enum Place {
    Beside,
    /// The folder lives as long as the index. `reason` says why it is not
    /// beside its store.
    Temporary {
        _folder: tempfile::TempDir,
        reason: String,
    },
    Memory {
        reason: String,
    },
}
impl Place {
    pub(super) fn reason(&self) -> Option<&str> {
        match self {
            Self::Beside => None,
            Self::Temporary { reason, .. } | Self::Memory { reason } => Some(reason),
        }
    }
}

/// Opens the index beside `source`, or elsewhere when it cannot be there. A
/// damaged one is deleted and made again.
pub(super) fn open(source: &Path, suffix: &str, format: &str, schema: &str) -> Result<Opened> {
    let path = sidecar_path(source, suffix);
    let mut opened = connect(&path, format, schema);
    if let Err(refused) = &opened
        && refused.cause == Cause::Damaged
        && remove(source, suffix).is_ok()
    {
        eprintln!("Building {} again: {}", path.display(), refused.message);
        opened = connect(&path, format, schema);
    }
    match opened {
        Ok((connection, reopened)) => Ok(Opened {
            connection,
            reopened,
            place: Place::Beside,
        }),
        Err(refused) => elsewhere(source, suffix, &refused, true, format, schema),
    }
}

/// Opens the index in a temporary folder, or in memory when that cannot hold
/// it. `beside` says that `refused` is about the index beside `source`, not
/// about one that already was in a temporary folder.
pub(super) fn elsewhere(
    source: &Path,
    suffix: &str,
    refused: &Refused,
    beside: bool,
    format: &str,
    schema: &str,
) -> Result<Opened> {
    let kept = |place: &str, why: &str| {
        let reason = format!(
            "The index cannot be written beside the evidence, so it is kept in {place} until the backend stops: {why}"
        );
        eprintln!("{}: {reason}", source.display());
        reason
    };
    let mut why = refused.message.clone();
    if beside {
        let path = sidecar_path(source, suffix);
        // The folder may not be there because nobody could make it.
        let folder = path.ancestors().skip(1).find(|folder| folder.is_dir());
        if let Some(cause) = folder.and_then(unwritable) {
            why = cause.to_owned();
        }
        match temporary(&path, refused, format, schema) {
            Ok((connection, reopened, folder)) => {
                return Ok(Opened {
                    connection,
                    reopened,
                    place: Place::Temporary {
                        _folder: folder,
                        reason: kept("a temporary folder", &why),
                    },
                });
            }
            Err(refused) => why = refused.message,
        }
    }
    let reason = kept("memory", &why);
    let connection = Connection::open_in_memory().map_err(health::error)?;
    connection
        .execute_batch("PRAGMA temp_store=MEMORY")
        .map_err(health::error)?;
    prepare(&connection, &source.display().to_string(), format, schema)
        .map_err(|refused| Error::new(500, refused.message).with_code(Code::IndexUnavailable))?;
    Ok(Opened {
        connection,
        reopened: false,
        place: Place::Memory { reason },
    })
}

/// Why `folder` takes no new file, which SQLite reports only as a file it
/// cannot open.
fn unwritable(folder: &Path) -> Option<&'static str> {
    let written = tempfile::tempfile_in(folder).and_then(|mut file| file.write_all(&[0; 4096]));
    match written.err()?.kind() {
        ErrorKind::StorageFull => Some(health::FULL),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            Some("the folder is read-only")
        }
        _ => None,
    }
}

/// Creates the database file private (0600) before SQLite opens it; SQLite
/// gives its write-ahead files the database's permissions. A link or other
/// non-file at the path is refused, never followed.
fn create_private(path: &Path) -> std::result::Result<(), Refused> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => return Ok(()),
        Ok(_) => return Err(Error::new(500, "Evidence index path is not a regular file").into()),
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        Err(_) => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => create_private(path),
        Err(error) => Err(error.into()),
    }
}

/// Why an index file cannot be used.
pub(super) struct Refused {
    pub(super) cause: Cause,
    pub(super) message: String,
}
impl Refused {
    pub(super) fn damaged(message: &str) -> Self {
        Self {
            cause: Cause::Damaged,
            message: message.to_owned(),
        }
    }
    pub(super) fn unwritable(message: String) -> Self {
        Self {
            cause: Cause::Unwritable,
            message,
        }
    }
}
impl From<rusqlite::Error> for Refused {
    fn from(error: rusqlite::Error) -> Self {
        Self {
            cause: health::cause(&error),
            message: health::message(&error),
        }
    }
}
impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self {
            cause: Cause::Other,
            message: error.message,
        }
    }
}

impl From<std::io::Error> for Refused {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::StorageFull => Self::unwritable(health::FULL.to_owned()),
            _ => Error::from(error).into(),
        }
    }
}

/// Opens the index file at `path`, or makes one. Returns whether it was there.
fn connect(
    path: &Path,
    format: &str,
    schema: &str,
) -> std::result::Result<(Connection, bool), Refused> {
    create_private(path)?;
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_secs(5))?;
    // Derived data: a crash may lose the last transaction, never corrupt one.
    let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::new(500, "Evidence index cannot use a write-ahead log").into());
    }
    connection.execute_batch(&format!(
        "PRAGMA synchronous=NORMAL; PRAGMA cache_size=-{CACHE_KIB}; PRAGMA temp_store=FILE;"
    ))?;
    let reopened = prepare(&connection, &path.display().to_string(), format, schema)?;
    Ok((connection, reopened))
}

/// Gives an open database the index's own tables, unless it has them, which
/// it returns.
fn prepare(
    connection: &Connection,
    seed: &str,
    format: &str,
    schema: &str,
) -> std::result::Result<bool, Refused> {
    connection.execute_batch(META)?;
    // An index opens from a read-only folder too, and would fail at its first
    // write instead of here.
    health::writable(connection)?;
    let stored: Option<String> = connection
        .query_row("SELECT format FROM meta WHERE id = 0", [], |row| row.get(0))
        .optional()?;
    let reopened = match stored {
        Some(stored) if stored == format => {
            // A table that is gone would come back empty below, and the index
            // would answer for a store it no longer describes.
            if health::objects(connection)? != health::expected(schema)? {
                return Err(Refused::damaged("its tables are not the index's own"));
            }
            true
        }
        Some(_) => {
            // Another format or layout: rebuild rather than migrate.
            drop_tables(connection)?;
            false
        }
        None if !health::objects(connection)?.is_empty() => {
            return Err(Refused::damaged("it holds other tables than an index"));
        }
        None => false,
    };
    connection.execute_batch(schema)?;
    if !reopened {
        connection.execute(
            "INSERT OR REPLACE INTO meta(id, format, epoch, identity, indexed_to, head, tail)
             VALUES (0, ?1, ?2, '', 0, '', '')",
            params![format, new_epoch(seed)],
        )?;
    }
    Ok(reopened)
}

/// An index in a private temporary folder. It starts from the index the
/// store's folder already has, so evidence made read-only after it was indexed
/// is not indexed again.
fn temporary(
    path: &Path,
    refused: &Refused,
    format: &str,
    schema: &str,
) -> std::result::Result<(Connection, bool, tempfile::TempDir), Refused> {
    let directory = tempfile::Builder::new()
        .prefix("reb-evidence-index-")
        .tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let fallback = directory.path().join("index.sqlite");
    if refused.cause == Cause::Unwritable {
        if copy_index(path, &fallback).is_ok()
            && let Ok((connection, reopened)) = connect(&fallback, format, schema)
        {
            return Ok((connection, reopened, directory));
        }
        remove(&fallback, "")?;
    }
    let (connection, reopened) = connect(&fallback, format, schema)?;
    Ok((connection, reopened, directory))
}

/// Copies an index nothing can write, with the transactions its write-ahead
/// log still holds.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    for extra in ["", "-wal"] {
        let named = |path: &Path| {
            let mut name = path.as_os_str().to_owned();
            name.push(extra);
            PathBuf::from(name)
        };
        let (from, to) = (named(from), named(to));
        match from.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {}
            Err(error) if extra == "-wal" && error.kind() == ErrorKind::NotFound => {
                continue;
            }
            Ok(_) => return Err(ErrorKind::InvalidInput.into()),
            Err(error) => return Err(error),
        }
        std::fs::copy(from, &to)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}
