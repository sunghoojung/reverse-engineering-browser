//! Whether an index file can still be used. An index is a cache of the store
//! beside it, so a damaged, truncated or foreign one is deleted and built
//! again, and one that cannot be written is built in a temporary folder.
//!
//! Damage shows only when a query reaches the damaged page, which can be in
//! any reader and long after the index was opened. So every SQLite error that
//! damage could cause raises one process-wide count, and each index checks
//! itself the next time it is opened after the count moved
//! (`Indexed::open`). A read that failed this way is run once more
//! (`app::http`), and finds the index rebuilt.
use crate::error::Error;
use rusqlite::{Connection, ErrorCode, OptionalExtension};
use std::sync::atomic::{AtomicU64, Ordering};

static SUSPECTED: AtomicU64 = AtomicU64::new(0);

/// How many index errors so far could come from a damaged index file. A
/// caller that failed while it moved can try again: each index checks itself
/// before its next use.
pub fn suspected() -> u64 {
    SUSPECTED.load(Ordering::Acquire)
}

/// What an SQLite error says about the index file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// Its bytes are not an index this version wrote.
    Damaged,
    /// The file or its folder cannot be written.
    ReadOnly,
    /// Another writer, a full disk or anything else a rebuild cannot fix.
    Other,
}

pub(super) fn cause(error: &rusqlite::Error) -> Cause {
    match error.sqlite_error_code() {
        Some(ErrorCode::ReadOnly | ErrorCode::CannotOpen | ErrorCode::PermissionDenied) => {
            Cause::ReadOnly
        }
        Some(
            ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::DiskFull
            | ErrorCode::OutOfMemory
            | ErrorCode::OperationInterrupted,
        ) => Cause::Other,
        // A missing table, a wrong value type and a row that is not there are
        // damage as much as a malformed page: this version wrote all of them.
        _ => Cause::Damaged,
    }
}

pub(super) fn error(error: rusqlite::Error) -> Error {
    if cause(&error) != Cause::Other {
        SUSPECTED.fetch_add(1, Ordering::AcqRel);
    }
    Error::new(
        500,
        format!(
            "Evidence index failed: {error}. The evidence is not affected: the index files beside it, whose names end in .events-v1, .requests-v2, .edges-v1, .profiles-v1 or .lookup-v1, can be deleted and are built again."
        ),
    )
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

/// Reads every page of an index that `suspected` says may be damaged.
pub(super) fn sound(connection: &Connection, format: &str, schema: &str) -> bool {
    let checked = || -> rusqlite::Result<bool> {
        writable(connection)?;
        let pages: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        let stored: Option<String> = connection
            .query_row("SELECT format FROM meta WHERE id = 0", [], |row| row.get(0))
            .optional()?;
        Ok(pages == "ok"
            && stored.as_deref() == Some(format)
            && objects(connection)? == expected(schema)?)
    };
    match checked() {
        Ok(sound) => sound,
        Err(error) => cause(&error) == Cause::Other,
    }
}
