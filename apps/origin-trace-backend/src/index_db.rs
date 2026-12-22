//! Disk-backed indexes beside the append-only evidence files.
//!
//! An index is a private SQLite database next to the file it describes
//! (`<file><suffix>`), so a session of any length is indexed once, reopens
//! after a restart without a rescan, and is answered from the database's
//! bounded page cache instead of every row held in memory. It is derived
//! data, never an authority: each use checks the file's device and inode, the
//! digests of its first and last indexed bytes, and that a file of the same
//! length was not modified since, and a file that was rewritten, truncated or
//! replaced is indexed again from byte 0 under a new epoch. The anchors a fold
//! commits are those of the bytes it read, and only while the file still holds
//! them, so a store rewritten in place during a fold is never described by the
//! rows of the file it replaced. Rows and the indexed position commit in one
//! transaction, so a crash leaves the position the rows describe. A damaged or
//! foreign database is deleted and built again (`health`). A directory that
//! cannot be written, such as a read-only bundle, gets one in a private
//! temporary directory that lives as long as the index.
//!
//! A line longer than any record, or one an index cannot read, hides only
//! itself: the lines before and after it are folded, and its byte range is
//! kept (`unreadable`) so that an answer can name it.
use crate::error::{Error, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod anchors;
mod health;
#[cfg(test)]
mod tests;
pub mod unreadable;

use anchors::{Folded, anchors, ends};
use health::Cause;
pub use health::{distrust, suspected};
pub use unreadable::{Unreadable, leave_out};

/// Bytes read from the file at a time while folding; the page cache, not
/// this buffer, holds the index.
const CHUNK: usize = 8 * 1024 * 1024;
/// Database page cache per index, in KiB (SQLite's negative `cache_size`).
const CACHE_KIB: i64 = 16 * 1024;
/// How long a file whose modification time moved while its length stood may
/// take to show the append that moved it: some file systems set the time first.
const APPEND_SETTLE: Duration = Duration::from_millis(50);

/// Where the index stands against its file, as of the last check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    /// Changes whenever the index is rebuilt from byte 0.
    pub epoch: String,
    /// The record boundary the index covers up to.
    pub indexed_to: u64,
    /// How far the last fold read the file. Between `indexed_to` and here
    /// there is no newline: a record still being written.
    pub scanned_to: u64,
    /// The file's length at the last check.
    pub file_end: u64,
    /// The bytes from `indexed_to` to `scanned_to` are already longer than any
    /// record, so no newline can make them one.
    pub long_line: bool,
    /// The index was found on disk rather than built in this process.
    pub reopened: bool,
}
impl Position {
    /// Every complete record of the file is indexed: the last fold read to
    /// the end, and what remains is at most one record still being written or
    /// a line too long to be one.
    /// A fold its deadline stopped leaves complete records unread however few
    /// bytes they span, so the remainder's length alone does not say so.
    pub fn caught_up(&self, record_bytes: u64) -> bool {
        self.indexed_to >= self.file_end
            || (self.scanned_to >= self.file_end
                && (self.long_line || self.file_end - self.indexed_to <= record_bytes))
    }
}

/// A line longer than any record whose newline no fold has reached yet. Only
/// its first bytes are kept, so a line of any length costs no memory, and the
/// next fold reads on from `read_to`.
struct LongLine {
    /// The index it was read for.
    epoch: String,
    start: u64,
    read_to: u64,
    /// One byte more than a record may have, so it reads as too long.
    prefix: Vec<u8>,
    folded: Folded,
}
impl LongLine {
    fn new(epoch: &str, start: u64, bytes: &[u8], max_line: usize) -> Self {
        let mut line = Self {
            epoch: epoch.to_owned(),
            start,
            read_to: start,
            prefix: bytes[..=max_line].to_vec(),
            folded: Folded::default(),
        };
        line.extend(bytes);
        line
    }
    fn extend(&mut self, bytes: &[u8]) {
        self.folded.add(self.read_to, bytes);
        self.read_to += bytes.len() as u64;
    }
    /// Whether `file`, `size` bytes long, still has the bytes this holds. They
    /// are not in the index yet, so its anchors do not cover them.
    fn stands_in(&self, file: &mut File, size: u64) -> Result<bool> {
        Ok(size >= self.read_to
            && read_range(file, self.start, self.start + self.prefix.len() as u64)? == self.prefix
            && self.folded.ends_at(file, self.read_to)?)
    }
}

/// A file's length and modification time. A store only grows, so a new time
/// under the same length is an edit in place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: u64,
    modified_ns: i64,
}
impl Stamp {
    pub fn of(metadata: &std::fs::Metadata) -> Self {
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
        Self {
            size: metadata.len(),
            modified_ns: modified.map_or(0, |time| time.as_nanos() as i64),
        }
    }
}

/// The index's own row: what it covers of which file.
struct Meta {
    epoch: String,
    identity: String,
    indexed_to: u64,
    anchors: (String, String),
    /// The file as the last fold measured it; None before the first.
    stamp: Option<Stamp>,
}

pub struct Sidecar {
    connection: Connection,
    /// The private directory holding the database when its file's own
    /// directory cannot, as for read-only evidence. It lives as long as the index.
    _temporary: Option<tempfile::TempDir>,
    /// Why the database is not beside its file, when it is not.
    temporary_reason: Option<String>,
    format: &'static str,
    schema: &'static str,
    reopened: bool,
    /// The file as the last check measured it, and as the index has it stored.
    checked: Stamp,
    stamped: Option<Stamp>,
    long_line: Option<LongLine>,
}

/// The path of the index `suffix` names for `source`.
pub fn sidecar_path(source: &Path, suffix: &str) -> PathBuf {
    let mut name = source.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    source.with_file_name(name)
}

/// Removes an index and its write-ahead files, as a capture clear does
/// before it empties the store the index describes.
pub fn remove(source: &Path, suffix: &str) -> Result<()> {
    let path = sidecar_path(source, suffix);
    for extra in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.clone().into_os_string();
        name.push(extra);
        match std::fs::remove_file(PathBuf::from(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.into());
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn identity_of(metadata: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", metadata.dev(), metadata.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", metadata.created().ok())
    }
}

pub fn read_range(file: &mut File, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0; (end - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub(crate) trait SqlResult<T> {
    fn sql(self) -> Result<T>;
}
impl<T> SqlResult<T> for rusqlite::Result<T> {
    fn sql(self) -> Result<T> {
        self.map_err(health::error)
    }
}

/// Tables every index has beside its own.
const META: &str = "CREATE TABLE IF NOT EXISTS unreadable(
    start INTEGER PRIMARY KEY, end INTEGER NOT NULL,
    kind INTEGER NOT NULL, reason TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS meta(
    id INTEGER PRIMARY KEY CHECK (id = 0),
    format TEXT NOT NULL,
    epoch TEXT NOT NULL,
    identity TEXT NOT NULL,
    indexed_to INTEGER NOT NULL,
    head TEXT NOT NULL,
    tail TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS stamp(
    id INTEGER PRIMARY KEY CHECK (id = 0),
    size INTEGER NOT NULL,
    modified_ns INTEGER NOT NULL)";

fn new_epoch(seed: &str) -> String {
    let seed = format!(
        "{}:{seed}:{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    );
    hex::encode(&Sha256::digest(seed)[..8])
}

/// Creates the database file private (0600) before SQLite opens it; SQLite
/// gives its write-ahead files the database's permissions. A link or other
/// non-file at the path is refused, never followed.
fn create_private(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => return Ok(()),
        Ok(_) => return Err(Error::new(500, "Evidence index path is not a regular file")),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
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
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => create_private(path),
        Err(error) => Err(error.into()),
    }
}

/// Why an index file cannot be used.
struct Refused {
    cause: Cause,
    message: String,
}
impl Refused {
    fn damaged(message: &str) -> Self {
        Self {
            cause: Cause::Damaged,
            message: message.to_owned(),
        }
    }
}
impl From<rusqlite::Error> for Refused {
    fn from(error: rusqlite::Error) -> Self {
        Self {
            cause: health::cause(&error),
            message: error.to_string(),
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
        "PRAGMA synchronous=NORMAL; PRAGMA cache_size=-{CACHE_KIB}; PRAGMA temp_store=FILE; {META};"
    ))?;
    // An index opens from a read-only folder too, and would fail at its first
    // write instead of here.
    health::writable(&connection)?;
    let stored: Option<String> = connection
        .query_row("SELECT format FROM meta WHERE id = 0", [], |row| row.get(0))
        .optional()?;
    let reopened = match stored {
        Some(stored) if stored == format => {
            // A table that is gone would come back empty below, and the index
            // would answer for a store it no longer describes.
            if health::objects(&connection)? != health::expected(schema)? {
                return Err(Refused::damaged("its tables are not the index's own"));
            }
            true
        }
        Some(_) => {
            // Another format or layout: rebuild rather than migrate.
            drop_tables(&connection)?;
            false
        }
        None if !health::objects(&connection)?.is_empty() => {
            return Err(Refused::damaged("it holds other tables than an index"));
        }
        None => false,
    };
    connection.execute_batch(schema)?;
    if !reopened {
        connection.execute(
            "INSERT OR REPLACE INTO meta(id, format, epoch, identity, indexed_to, head, tail)
             VALUES (0, ?1, ?2, '', 0, '', '')",
            params![format, new_epoch(&path.display().to_string())],
        )?;
    }
    Ok((connection, reopened))
}

fn drop_tables(connection: &Connection) -> Result<()> {
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .sql()?
        .query_map([], |row| row.get(0))
        .sql()?
        .collect::<rusqlite::Result<_>>()
        .sql()?;
    for table in tables {
        connection
            .execute_batch(&format!("DROP TABLE IF EXISTS \"{table}\""))
            .sql()?;
    }
    connection.execute_batch(META).sql()?;
    Ok(())
}

/// An index for a folder that cannot hold one, in a private directory. It
/// starts from the index the folder already has, so evidence made read-only
/// after it was indexed is not indexed again.
fn temporary(
    path: &Path,
    refused: &Refused,
    format: &str,
    schema: &str,
) -> Result<(Connection, bool, tempfile::TempDir)> {
    let directory = tempfile::Builder::new()
        .prefix("reb-evidence-index-")
        .tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let fallback = directory.path().join("index.sqlite");
    let failed = |refused: Refused| Error::new(500, refused.message);
    if refused.cause == Cause::ReadOnly && copy_index(path, &fallback).is_ok() {
        if let Ok((connection, reopened)) = connect(&fallback, format, schema) {
            return Ok((connection, reopened, directory));
        }
        remove(&fallback, "")?;
    }
    let (connection, reopened) = connect(&fallback, format, schema).map_err(failed)?;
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
            Err(error) if extra == "-wal" && error.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Ok(_) => return Err(std::io::ErrorKind::InvalidInput.into()),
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

impl Sidecar {
    /// Opens or creates the index `suffix` names for `source`. `format` names
    /// the row layout; an index of another format is rebuilt. `schema` is
    /// idempotent SQL creating the index's own tables.
    pub fn open(
        source: &Path,
        suffix: &str,
        format: &'static str,
        schema: &'static str,
    ) -> Result<Self> {
        let path = sidecar_path(source, suffix);
        let mut opened = connect(&path, format, schema);
        if let Err(refused) = &opened
            && refused.cause == Cause::Damaged
            && remove(source, suffix).is_ok()
        {
            eprintln!("Building {} again: {}", path.display(), refused.message);
            opened = connect(&path, format, schema);
        }
        let (connection, reopened, temporary) = match opened {
            Ok((connection, reopened)) => (connection, reopened, None),
            Err(refused) => {
                eprintln!(
                    "Indexing {} in a temporary directory: {}",
                    source.display(),
                    refused.message
                );
                let (connection, reopened, directory) = temporary(&path, &refused, format, schema)?;
                let reason = format!(
                    "The index cannot be written beside the evidence, so it is kept in a temporary folder until the backend stops: {}",
                    refused.message
                );
                (connection, reopened, Some((directory, reason)))
            }
        };
        let (directory, temporary_reason) = temporary.unzip();
        Ok(Self {
            connection,
            _temporary: directory,
            temporary_reason,
            format,
            schema,
            reopened,
            checked: Stamp::default(),
            stamped: None,
            long_line: None,
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Why the database lives in a temporary directory, when it does.
    pub fn temporary_reason(&self) -> Option<&str> {
        self.temporary_reason.as_deref()
    }

    /// Whether the index can still be read whole and written.
    fn sound(&self) -> bool {
        health::sound(&self.connection, self.format, self.schema)
    }

    fn meta(&self) -> Result<Meta> {
        self.connection
            .prepare_cached(
                "SELECT m.epoch, m.identity, m.indexed_to, m.head, m.tail, s.size, s.modified_ns
                 FROM meta m LEFT JOIN stamp s ON s.id = m.id WHERE m.id = 0",
            )
            .sql()?
            .query_row([], |row| {
                let stamp = row.get::<_, Option<i64>>(5)?.zip(row.get(6)?);
                Ok(Meta {
                    epoch: row.get(0)?,
                    identity: row.get(1)?,
                    indexed_to: row.get::<_, i64>(2)? as u64,
                    anchors: (row.get(3)?, row.get(4)?),
                    stamp: stamp.map(|(size, modified_ns)| Stamp {
                        size: size as u64,
                        modified_ns,
                    }),
                })
            })
            .sql()
    }

    /// Empties every table under a new epoch, for a file that is no longer
    /// the one indexed.
    pub fn reset(&mut self, identity: &str) -> Result<()> {
        drop_tables(&self.connection)?;
        self.connection.execute_batch(self.schema).sql()?;
        self.connection
            .execute(
                "INSERT OR REPLACE INTO meta(id, format, epoch, identity, indexed_to, head, tail)
                 VALUES (0, ?1, ?2, ?3, 0, '', '')",
                params![self.format, new_epoch(identity), identity],
            )
            .sql()?;
        // Returns the dropped pages, which held captured text, to the file system.
        self.connection
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
            .sql()?;
        self.reopened = false;
        self.long_line = None;
        Ok(())
    }

    /// Checks the index against `file`, rebuilding it when the file is not
    /// the one it describes, and returns where it stands. An edit in place is
    /// known by a new modification time under the length the last fold saw.
    /// One followed by an append before the next check is noticed only by a
    /// read of a line it moved (`record`).
    pub fn check(&mut self, file: &mut File) -> Result<Position> {
        let metadata = file.metadata()?;
        let identity = identity_of(&metadata);
        self.checked = Stamp::of(&metadata);
        let mut meta = self.meta()?;
        let same = meta.identity == identity
            && meta.indexed_to <= self.checked.size
            && (meta.indexed_to == 0
                || ends(file, meta.indexed_to)?.as_ref().map(anchors) == Some(meta.anchors))
            && !edited(file, meta.stamp, self.checked)?;
        if !same {
            self.reset(&identity)?;
            meta = self.meta()?;
        }
        self.stamped = meta.stamp;
        if let Some(line) = &self.long_line
            && (line.epoch != meta.epoch
                || line.start != meta.indexed_to
                || !line.stands_in(file, self.checked.size)?)
        {
            self.long_line = None;
        }
        let long_line = self.long_line.as_ref();
        Ok(Position {
            epoch: meta.epoch,
            indexed_to: meta.indexed_to,
            scanned_to: long_line.map_or(meta.indexed_to, |line| line.read_to),
            file_end: self.checked.size,
            long_line: long_line.is_some(),
            reopened: self.reopened,
        })
    }

    /// The position of an index whose file does not exist: empty.
    pub fn missing(&mut self) -> Result<Position> {
        let meta = self.meta()?;
        if meta.indexed_to > 0 || !meta.identity.is_empty() {
            self.reset("")?;
        }
        Ok(Position {
            epoch: self.meta()?.epoch,
            indexed_to: 0,
            scanned_to: 0,
            file_end: 0,
            long_line: false,
            reopened: self.reopened,
        })
    }

    /// Folds complete lines after the indexed position into one transaction:
    /// at most `budget` bytes, and no new chunk after `deadline`. `each` sees
    /// every terminated line with its byte range; the bytes after the last
    /// newline wait for a later fold. Of a line longer than `max_line` that a
    /// chunk does not hold whole, `each` sees the first `max_line + 1` bytes,
    /// with the range of all of it, once its newline is found. A file that
    /// changed under the fold commits nothing and is checked again, which
    /// rebuilds an index whose prefix it no longer holds.
    pub fn fold(
        &mut self,
        file: &mut File,
        position: &Position,
        budget: u64,
        deadline: Instant,
        max_line: usize,
        each: &mut dyn Fold,
    ) -> Result<Position> {
        let from = position.indexed_to;
        let mut long_line = self
            .long_line
            .take_if(|line| line.epoch == position.epoch && line.start == from);
        let mut read_to = long_line.as_ref().map_or(from, |line| line.read_to);
        let limit = position.file_end.min(read_to.saturating_add(budget));
        let stamp = (self.stamped != Some(self.checked)).then_some(self.checked);
        if limit <= read_to {
            self.long_line = long_line;
            if let Some(stamp) = stamp {
                write_stamp(&self.connection, stamp)?;
                self.stamped = Some(stamp);
            }
            return Ok(position.clone());
        }
        let transaction = self.connection.transaction().sql()?;
        each.begin();
        let mut at = from;
        let mut pending = Vec::new();
        let mut folded = Folded::default();
        let mut truncated = false;
        file.seek(SeekFrom::Start(read_to))?;
        while read_to < limit && Instant::now() < deadline {
            let size = ((limit - read_to) as usize).min(CHUNK);
            let mut chunk = std::mem::take(&mut pending);
            let carried = chunk.len();
            chunk.resize(carried + size, 0);
            match file.read_exact(&mut chunk[carried..]) {
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    truncated = true;
                    break;
                }
                read => read?,
            }
            read_to += size as u64;
            let mut rest = chunk.as_slice();
            if let Some(mut line) = long_line.take() {
                let newline = rest.iter().position(|byte| *byte == b'\n');
                let (tail, after) = rest.split_at(newline.map_or(rest.len(), |at| at + 1));
                line.extend(tail);
                if newline.is_none() {
                    long_line = Some(line);
                    continue;
                }
                each.line(&transaction, &line.prefix, line.start, line.read_to)?;
                folded.append(&line.folded);
                at = line.read_to;
                rest = after;
            }
            if let Some(last) = rest.iter().rposition(|byte| *byte == b'\n') {
                let (lines, after) = rest.split_at(last + 1);
                folded.add(at, lines);
                for line in lines.split_inclusive(|byte| *byte == b'\n') {
                    let start = at;
                    at += line.len() as u64;
                    each.line(&transaction, &line[..line.len() - 1], start, at)?;
                }
                rest = after;
            }
            if rest.len() > max_line {
                long_line = Some(LongLine::new(&position.epoch, at, rest, max_line));
            } else {
                pending = rest.to_vec();
            }
        }
        each.finish(&transaction)?;
        if at > from || truncated {
            let stored = transaction
                .query_row("SELECT head, tail FROM meta WHERE id = 0", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .sql()?;
            let held = if truncated {
                None
            } else {
                folded.anchors(file, &stored, from, at)?
            };
            let Some((head, tail)) = held else {
                drop(transaction);
                return self.check(file);
            };
            transaction
                .execute(
                    "UPDATE meta SET indexed_to = ?1, head = ?2, tail = ?3 WHERE id = 0",
                    params![at as i64, head, tail],
                )
                .sql()?;
        }
        if let Some(stamp) = stamp {
            write_stamp(&transaction, stamp)?;
        }
        transaction.commit().sql()?;
        self.stamped = stamp.or(self.stamped);
        let position = Position {
            indexed_to: at,
            scanned_to: read_to,
            long_line: long_line.is_some(),
            ..position.clone()
        };
        self.long_line = long_line;
        Ok(position)
    }
}

fn write_stamp(connection: &Connection, stamp: Stamp) -> Result<()> {
    connection
        .prepare_cached("INSERT OR REPLACE INTO stamp(id, size, modified_ns) VALUES (0, ?1, ?2)")
        .sql()?
        .execute(params![stamp.size as i64, stamp.modified_ns])
        .sql()?;
    Ok(())
}

/// Whether the file was modified since `stored` without growing.
pub(crate) fn edited(file: &File, stored: Option<Stamp>, now: Stamp) -> Result<bool> {
    let Some(stored) = stored else {
        return Ok(false);
    };
    if now.size != stored.size || now.modified_ns == stored.modified_ns {
        return Ok(false);
    }
    std::thread::sleep(APPEND_SETTLE);
    Ok(file.metadata()?.len() == stored.size)
}

/// What a fold does with each terminated line, and before its transaction
/// commits: an index that changes rows in memory writes them back there, so
/// they commit with the position they describe.
pub trait Fold {
    /// Called before each fold's first line, so state a failed fold left
    /// behind is not written with the next one.
    fn begin(&mut self) {}
    fn line(
        &mut self,
        transaction: &Transaction<'_>,
        line: &[u8],
        start: u64,
        end: u64,
    ) -> Result<()>;
    fn finish(&mut self, _transaction: &Transaction<'_>) -> Result<()> {
        Ok(())
    }
}
impl<F: FnMut(&Transaction<'_>, &[u8], u64, u64) -> Result<()>> Fold for F {
    fn line(
        &mut self,
        transaction: &Transaction<'_>,
        line: &[u8],
        start: u64,
        end: u64,
    ) -> Result<()> {
        self(transaction, line, start, end)
    }
}

/// SQL functions or collations an index's queries use, registered on each
/// connection it opens.
pub type Setup = fn(&Connection) -> rusqlite::Result<()>;

/// One file and its index, opened when first used. A missing file has an
/// empty index; a capture clear removes the index from disk.
pub struct Indexed {
    source: PathBuf,
    suffix: &'static str,
    format: &'static str,
    schema: &'static str,
    setup: Option<Setup>,
    sidecar: Option<Sidecar>,
    /// `suspected` when the open index was last known to be sound.
    trusted_at: u64,
}
impl Indexed {
    pub fn new(
        source: &Path,
        suffix: &'static str,
        format: &'static str,
        schema: &'static str,
    ) -> Self {
        Self {
            source: source.to_owned(),
            suffix,
            format,
            schema,
            setup: None,
            sidecar: None,
            trusted_at: 0,
        }
    }

    pub fn with_setup(mut self, setup: Setup) -> Self {
        self.setup = Some(setup);
        self
    }

    /// `open`, and `deadline` moved by the time it took. A first open can be
    /// slow on a busy machine, and the time a caller gives is for reading the
    /// store: spent on the open, it would answer with nothing folded.
    pub fn open_by(&mut self, deadline: Instant) -> Result<Option<(File, Position, Instant)>> {
        let opening = Instant::now();
        Ok(self
            .open()?
            .map(|(file, position)| (file, position, deadline + opening.elapsed())))
    }

    /// The file and the index checked against it; None when there is no file.
    /// An index that turns out damaged is deleted and opened again, once.
    pub fn open(&mut self) -> Result<Option<(File, Position)>> {
        let mut file = match crate::evidence::regular_file(&self.source) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(sidecar) = &mut self.sidecar {
                    sidecar.missing()?;
                }
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let suspected = suspected();
        self.trust()?;
        let position = match self.sidecar().check(&mut file) {
            Err(_) if self::suspected() != suspected => {
                self.trust()?;
                self.sidecar().check(&mut file)?
            }
            checked => checked?,
        };
        Ok(Some((file, position)))
    }

    /// Opens the index if it is not open, after closing one that an error
    /// since its last use shows to be damaged.
    fn trust(&mut self) -> Result<()> {
        let suspected = suspected();
        if self.trusted_at != suspected
            && self
                .sidecar
                .as_ref()
                .is_some_and(|sidecar| !sidecar.sound())
        {
            let path = sidecar_path(&self.source, self.suffix);
            eprintln!(
                "Building {} again: it is damaged or cannot be written",
                path.display()
            );
            self.sidecar = None;
            // Where it cannot be deleted, opening it finds the damage again
            // and builds one in a temporary directory.
            let _ = remove(&self.source, self.suffix);
        }
        self.trusted_at = suspected;
        if self.sidecar.is_none() {
            let sidecar = Sidecar::open(&self.source, self.suffix, self.format, self.schema)?;
            if let Some(setup) = self.setup {
                setup(sidecar.connection()).sql()?;
            }
            self.sidecar = Some(sidecar);
        }
        Ok(())
    }

    /// The open index; `open` must have returned a file.
    pub fn sidecar(&mut self) -> &mut Sidecar {
        self.sidecar.as_mut().expect("an opened index")
    }

    /// Why the open index lives in a temporary directory, when it does.
    pub fn temporary_reason(&self) -> Option<&str> {
        self.sidecar.as_ref().and_then(Sidecar::temporary_reason)
    }

    /// The open index's database, if it has been opened.
    pub fn connection(&self) -> Option<&Connection> {
        self.sidecar.as_ref().map(Sidecar::connection)
    }

    /// Closes the index and removes it from disk.
    pub fn discard(&mut self) -> Result<()> {
        self.sidecar = None;
        remove(&self.source, self.suffix)
    }
}

/// The record at its indexed range, as `parse` reads its line. A range that
/// holds none belongs to an index of other bytes than the store's, damaged or
/// made before the store was edited, so it is built again (`distrust`).
pub fn record<T>(
    connection: &Connection,
    file: &mut File,
    start: i64,
    end: i64,
    parse: impl FnOnce(&[u8]) -> Option<T>,
) -> Result<T> {
    let length = file.metadata()?.len();
    let held = start >= 0 && end > start && end as u64 <= length;
    let parsed = if held {
        read_range(file, start as u64, end as u64)?
            .strip_suffix(b"\n")
            .and_then(parse)
    } else {
        None
    };
    parsed.ok_or_else(|| distrust(connection))
}

/// u64 identifiers keep their bits in SQLite's signed integers. Equality and
/// joins are exact; ordering is only meaningful below 2^63.
pub fn key(value: u64) -> i64 {
    value as i64
}
