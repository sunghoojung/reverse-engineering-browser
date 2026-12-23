//! Disk-backed indexes beside the append-only evidence files.
//!
//! An index is a private SQLite database next to the file it describes
//! (`<file><suffix>`), so a session of any length is indexed once, reopens
//! after a restart without a rescan, and is answered from the database's
//! bounded page cache instead of every row held in memory. It is derived
//! data, never an authority: each use checks the file's device and inode, the
//! digests of its first and last indexed bytes, and the times of a file of the
//! same length (`file_stamp`), and a file that was rewritten, truncated,
//! replaced or changed in place is indexed again from byte 0 under a new
//! epoch. The anchors a fold commits are those of the bytes it read, and only
//! while the file still holds them, so a store rewritten in place during a
//! fold is never described by the rows of the file it replaced. Rows and the
//! indexed position commit in one transaction, so a crash leaves the position
//! the rows describe. A damaged or foreign database is deleted and built again
//! (`health`). Where the folder cannot hold one, as in a read-only bundle or
//! on a full disk, it is kept elsewhere for as long as it is open (`open`).
//!
//! A line longer than any record, or one an index cannot read, hides only
//! itself: the lines before and after it are folded, and its byte range is
//! kept (`unreadable`) so that an answer can name it.
use crate::{error::Result, file_stamp::Stamp};
use rusqlite::{Connection, Transaction, params};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Instant,
};

mod anchors;
mod health;
mod open;
mod temporary;
#[cfg(test)]
mod tests;
pub mod unreadable;

use anchors::{Folded, anchors, ends};
use health::Cause;
pub use health::{again, distrust, failed, suspected};
use open::{Place, Refused};
pub use temporary::remove_abandoned;
pub use unreadable::{Unreadable, leave_out};

/// Bytes read from the file at a time while folding; the page cache, not
/// this buffer, holds the index.
const CHUNK: usize = 8 * 1024 * 1024;
/// Database page cache per index, in KiB (SQLite's negative `cache_size`).
const CACHE_KIB: i64 = 16 * 1024;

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
    place: Place,
    /// Why it can hold no more where it is, once a write failed on that.
    unwritable: Option<String>,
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
    bytes INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    changed INTEGER NOT NULL)";

fn new_epoch(seed: &str) -> String {
    let seed = format!(
        "{}:{seed}:{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    );
    hex::encode(&Sha256::digest(seed)[..8])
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
        Ok(Self::new(
            open::open(source, suffix, format, schema)?,
            format,
            schema,
        ))
    }

    fn new(opened: open::Opened, format: &'static str, schema: &'static str) -> Self {
        Self {
            connection: opened.connection,
            place: opened.place,
            unwritable: None,
            format,
            schema,
            reopened: opened.reopened,
            checked: Stamp::default(),
            stamped: None,
            long_line: None,
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Why the database is not beside its file, when it is not.
    pub fn temporary_reason(&self) -> Option<&str> {
        self.place.reason()
    }

    /// Why the index cannot be read whole or written any more, if so.
    fn refused(&self) -> Option<Refused> {
        match &self.unwritable {
            Some(message) => Some(Refused::unwritable(message.clone())),
            None => health::refused(&self.connection, self.format, self.schema),
        }
    }

    /// Runs what writes to the index, and notes when it can hold no more, as
    /// on a full disk. A probe later could not tell: a small write may still
    /// succeed where the next fold's does not.
    fn writing<T>(&mut self, write: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let (written, unwritable) = writing(|| write(self));
        if written.is_err() {
            self.unwritable = unwritable;
        }
        written
    }

    fn meta(&self) -> Result<Meta> {
        self.connection
            .prepare_cached(
                "SELECT m.epoch, m.identity, m.indexed_to, m.head, m.tail,
                        s.bytes, s.inode, s.modified, s.changed
                 FROM meta m LEFT JOIN stamp s ON s.id = m.id WHERE m.id = 0",
            )
            .sql()?
            .query_row([], |row| {
                let stamp = match row.get::<_, Option<i64>>(5)? {
                    None => None,
                    Some(bytes) => Some(Stamp {
                        bytes: bytes as u64,
                        inode: row.get::<_, i64>(6)? as u64,
                        modified: row.get(7)?,
                        changed: row.get(8)?,
                    }),
                };
                Ok(Meta {
                    epoch: row.get(0)?,
                    identity: row.get(1)?,
                    indexed_to: row.get::<_, i64>(2)? as u64,
                    anchors: (row.get(3)?, row.get(4)?),
                    stamp,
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
    /// known by other times under the length the last fold saw (`Stamp`).
    /// One followed by an append before the next check is noticed only by a
    /// read of a line it moved (`record`).
    pub fn check(&mut self, file: &mut File) -> Result<Position> {
        self.writing(|index| index.checked(file))
    }

    fn checked(&mut self, file: &mut File) -> Result<Position> {
        let metadata = file.metadata()?;
        let identity = identity_of(&metadata);
        self.checked = Stamp::of(&metadata);
        let mut meta = self.meta()?;
        let same = meta.identity == identity
            && meta.indexed_to <= self.checked.bytes
            && (meta.indexed_to == 0
                || ends(file, meta.indexed_to)?.as_ref().map(anchors) == Some(meta.anchors))
            && !match meta.stamp {
                Some(stamp) => stamp.changed_in_place(file, self.checked)?,
                None => false,
            };
        if !same {
            self.reset(&identity)?;
            meta = self.meta()?;
        }
        self.stamped = meta.stamp;
        if let Some(line) = &self.long_line
            && (line.epoch != meta.epoch
                || line.start != meta.indexed_to
                || !line.stands_in(file, self.checked.bytes)?)
        {
            self.long_line = None;
        }
        let long_line = self.long_line.as_ref();
        Ok(Position {
            epoch: meta.epoch,
            indexed_to: meta.indexed_to,
            scanned_to: long_line.map_or(meta.indexed_to, |line| line.read_to),
            file_end: self.checked.bytes,
            long_line: long_line.is_some(),
            reopened: self.reopened,
        })
    }

    /// The position of an index whose file does not exist: empty.
    pub fn missing(&mut self) -> Result<Position> {
        self.writing(Self::emptied)
    }

    fn emptied(&mut self) -> Result<Position> {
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
        self.writing(|index| index.fold_lines(file, position, budget, deadline, max_line, each))
    }

    fn fold_lines(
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

/// Runs what writes to an index, and says why the index can hold no more when
/// that is what stopped it.
pub fn writing<T, E>(
    write: impl FnOnce() -> std::result::Result<T, E>,
) -> (std::result::Result<T, E>, Option<String>) {
    health::take_unwritable();
    let written = write();
    let unwritable = match written {
        Ok(_) => None,
        Err(_) => health::take_unwritable(),
    };
    (written, unwritable)
}

fn write_stamp(connection: &Connection, stamp: Stamp) -> Result<()> {
    connection
        .prepare_cached(
            "INSERT OR REPLACE INTO stamp(id, bytes, inode, modified, changed)
             VALUES (0, ?1, ?2, ?3, ?4)",
        )
        .sql()?
        .execute(params![
            stamp.bytes as i64,
            stamp.inode as i64,
            stamp.modified,
            stamp.changed
        ])
        .sql()?;
    Ok(())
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

    /// The file this indexes.
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// Its name in the session folder.
    pub fn source_name(&self) -> String {
        self.source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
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
        let position = again(|| {
            self.trust()?;
            self.sidecar().check(&mut file)
        })?;
        Ok(Some((file, position)))
    }

    /// Opens the index if it is not open, after closing one that an error
    /// since its last use shows to be damaged. Returns whether the database is
    /// another one than before. An index that is not folded from the lines of
    /// one file has its own checks for `open`, and only this in common.
    pub fn trust(&mut self) -> Result<bool> {
        let suspected = suspected();
        let refused = match &self.sidecar {
            Some(sidecar) if self.trusted_at != suspected => sidecar.refused(),
            _ => None,
        };
        let mut moved = None;
        if let Some(refused) = refused {
            let beside = self.temporary_reason().is_none();
            self.sidecar = None;
            if refused.cause == Cause::Unwritable {
                // The index beside the store keeps what it has, for a backend
                // that finds room again.
                moved = Some(open::elsewhere(
                    &self.source,
                    self.suffix,
                    &refused,
                    beside,
                    self.format,
                    self.schema,
                )?);
            } else {
                let path = sidecar_path(&self.source, self.suffix);
                eprintln!("Building {} again: {}", path.display(), refused.message);
                // Where it cannot be deleted, opening it finds the damage
                // again and builds one elsewhere.
                let _ = remove(&self.source, self.suffix);
            }
        }
        self.trusted_at = suspected;
        let opens = self.sidecar.is_none();
        if opens {
            let sidecar = match moved {
                Some(opened) => Sidecar::new(opened, self.format, self.schema),
                None => Sidecar::open(&self.source, self.suffix, self.format, self.schema)?,
            };
            if let Some(setup) = self.setup {
                setup(sidecar.connection()).sql()?;
            }
            self.sidecar = Some(sidecar);
        }
        Ok(opens)
    }

    /// Notes that the open index can hold no more where it is (`writing`), so
    /// that `trust` moves it.
    pub fn refuse_writes(&mut self, why: String) {
        self.sidecar().unwritable = Some(why);
    }

    /// The open index; `open` must have returned a file.
    pub fn sidecar(&mut self) -> &mut Sidecar {
        self.sidecar.as_mut().expect("an opened index")
    }

    /// Why the open index is not beside its file, when it is not.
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
