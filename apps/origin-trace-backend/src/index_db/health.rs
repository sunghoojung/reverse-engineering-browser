//! Whether an index file can still be used. An index is a cache of the store
//! beside it, so a damaged, truncated or foreign one is deleted and built
//! again, and one that cannot be written is kept elsewhere (`open`).
//!
//! Damage shows only when a query reaches the damaged page, which can be in
//! any reader and long after the index was opened. So every SQLite error that
//! damage could cause raises one process-wide count, and each index checks
//! itself the next time it is opened after the count moved
//! (`Indexed::open`). A read that failed this way is run once more
//! (`again`, and a whole GET in `app::http`), and finds the index rebuilt.
use super::open::Refused;
use crate::error::{Code, Error};
use rusqlite::{Connection, ErrorCode, OptionalExtension, ffi};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
};

static SUSPECTED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Why this thread's last failed index write found nothing more can be
    /// written, until its index takes it (`Sidecar::writing`).
    static UNWRITABLE: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(super) fn take_unwritable() -> Option<String> {
    UNWRITABLE.take()
}

/// How many index errors so far could come from a damaged index file. A
/// caller that failed while it moved can try again: each index checks itself
/// before its next use.
pub fn suspected() -> u64 {
    SUSPECTED.load(Ordering::Acquire)
}

/// Runs `read`, and once more when it failed on what may be a damaged index,
/// which is built again when it is next opened. Only for what changes nothing
/// but indexes: what the first run did is not taken back.
pub fn again<T, E>(
    mut read: impl FnMut() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let before = suspected();
    match read() {
        Err(_) if suspected() != before => read(),
        answer => answer,
    }
}

/// What an SQLite error says about the index file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// Its bytes are not an index this version wrote.
    Damaged,
    /// The file or its folder cannot be written, or its disk is full.
    Unwritable,
    /// Another writer, or anything else a rebuild cannot fix.
    Other,
}

/// A log that cannot be made longer reports only an I/O error.
fn full(error: &rusqlite::Error) -> bool {
    error.sqlite_error().is_some_and(|error| {
        error.code == ErrorCode::DiskFull || error.extended_code == ffi::SQLITE_IOERR_SHMSIZE
    })
}

pub(super) fn message(error: &rusqlite::Error) -> String {
    if full(error) {
        FULL.to_owned()
    } else {
        error.to_string()
    }
}

pub(super) const FULL: &str = "the disk is full";

pub(super) fn cause(error: &rusqlite::Error) -> Cause {
    if full(error)
        || error.sqlite_error().is_some_and(|error| {
            [
                ffi::SQLITE_IOERR_WRITE,
                ffi::SQLITE_IOERR_FSYNC,
                ffi::SQLITE_IOERR_TRUNCATE,
            ]
            .contains(&error.extended_code)
        })
    {
        return Cause::Unwritable;
    }
    match error.sqlite_error_code() {
        Some(ErrorCode::ReadOnly | ErrorCode::CannotOpen | ErrorCode::PermissionDenied) => {
            Cause::Unwritable
        }
        Some(
            ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::OutOfMemory
            | ErrorCode::OperationInterrupted,
        ) => Cause::Other,
        // A missing table, a wrong value type and a row that is not there are
        // damage as much as a malformed page: this version wrote all of them.
        _ => Cause::Damaged,
    }
}

/// Notes what an SQLite error says about the index it came from, and returns
/// its text.
pub fn failed(error: &rusqlite::Error) -> String {
    let cause = cause(error);
    if cause != Cause::Other {
        SUSPECTED.fetch_add(1, Ordering::AcqRel);
    }
    let error = message(error);
    if cause == Cause::Unwritable {
        UNWRITABLE.set(Some(error.clone()));
    }
    error
}

pub(super) fn error(error: rusqlite::Error) -> Error {
    let error = failed(&error);
    Error::new(
        500,
        format!(
            "Evidence index failed: {error}. The evidence is not affected: the index files beside it, whose names end in .events-v1, .requests-v2, .edges-v1, .profiles-v1 or .lookup-v1, can be deleted and are built again."
        ),
    )
    .with_code(Code::IndexUnavailable)
}

/// Marks an index whose rows do not say what its file or its own format does,
/// which no page check can find, so that its next use builds it again.
pub fn distrust(connection: &Connection) -> Error {
    // An index that cannot be marked cannot be trusted either way.
    let _ = connection.execute("UPDATE meta SET format = 'damaged' WHERE id = 0", []);
    SUSPECTED.fetch_add(1, Ordering::AcqRel);
    Error::new(
        500,
        "An evidence index did not match its store and is built again from it. Try again.",
    )
    .with_code(Code::IndexUnavailable)
}

/// The database's own tables and indexes with the SQL that made them, without
/// those every index has (`META`).
pub(super) fn objects(connection: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    connection
        .prepare(
            "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL
             AND name NOT IN ('meta', 'stamp', 'unreadable') ORDER BY name",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// The objects `schema` creates in an empty database.
pub(super) fn expected(schema: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let empty = Connection::open_in_memory()?;
    empty.execute_batch(schema)?;
    objects(&empty)
}

/// Fails when the database cannot be written, as one in a read-only folder
/// cannot although it opens. A lock another writer holds is not a failure.
pub(super) fn writable(connection: &Connection) -> rusqlite::Result<()> {
    match connection.execute_batch("BEGIN IMMEDIATE; ROLLBACK;") {
        Err(error) if cause(&error) == Cause::Other => Ok(()),
        probed => probed,
    }
}

/// Reads every page of an index that `suspected` says may be damaged, and
/// says what is wrong with it.
pub(super) fn refused(connection: &Connection, format: &str, schema: &str) -> Option<Refused> {
    let checked = || -> rusqlite::Result<bool> {
        writable(connection)?;
        // The damage is in the file: a page this connection read before is
        // read again.
        connection.execute_batch("PRAGMA shrink_memory")?;
        let pages: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        let stored: Option<String> = connection
            .query_row("SELECT format FROM meta WHERE id = 0", [], |row| row.get(0))
            .optional()?;
        Ok(pages == "ok"
            && stored.as_deref() == Some(format)
            && objects(connection)? == expected(schema)?)
    };
    match checked() {
        Ok(true) => None,
        Ok(false) => Some(Refused::damaged("it is damaged")),
        Err(error) => Some(Refused::from(error)).filter(|refused| refused.cause != Cause::Other),
    }
}
