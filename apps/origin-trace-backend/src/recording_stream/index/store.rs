//! Opening the index of a stream, and where it is kept. It gets the treatment
//! of every other index (`index_db`): one of another version, damaged or half
//! written is deleted and built again, also when a read finds that long after
//! it was opened, and one that cannot be beside the recording is kept in a
//! private temporary folder, or in memory when that cannot hold it either.
use super::{Index, SCHEMA, Stored, sql};
use crate::{
    index_db,
    recording_stream::error::{Reason, Result, StreamError},
};
use rusqlite::{Connection, OpenFlags, backup::Backup};
use std::{
    fs::DirBuilder,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

/// The number after the slash is the layout: one more whenever a table, or
/// what a row means, changes.
const FORMAT: &str = "reb-recording-index-v1/21";

pub(super) enum Store {
    /// The one index of a reader, which its builder writes.
    Kept(Box<index_db::Indexed>),
    /// What one answer reads: the index as it was at one moment.
    Read(Connection),
}

impl Store {
    pub(super) fn connection(&self) -> &Connection {
        match self {
            Store::Kept(kept) => kept.connection().expect("an opened index"),
            Store::Read(connection) => connection,
        }
    }
}

/// Where an index is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Home {
    /// None in memory.
    pub path: Option<PathBuf>,
    /// Why it is not beside the recording, when it is not.
    pub reason: Option<String>,
}

fn unusable(error: crate::error::Error) -> StreamError {
    StreamError::new(Reason::Index, error.message)
}

impl Index {
    /// Opens the index of one stream, making it if it is not there and making
    /// it again when it cannot be used.
    pub fn open(path: &Path) -> Result<Index> {
        if let Some(parent) = path.parent() {
            // Where the folder cannot be made, the index is kept elsewhere.
            let _ = DirBuilder::new().recursive(true).mode(0o700).create(parent);
        }
        let mut index = Index {
            store: Store::Kept(Box::new(index_db::Indexed::new(path, "", FORMAT, SCHEMA))),
            stored: None,
        };
        index_db::again(|| index.trust())?;
        Ok(index)
    }

    /// Before each use: an index that an error since the last use shows to be
    /// damaged is built again, and one that can hold no more where it is is
    /// moved. Returns whether this is another database than before.
    pub fn trust(&mut self) -> Result<bool> {
        let Store::Kept(kept) = &mut self.store else {
            return Ok(false);
        };
        let other = kept.trust().map_err(unusable)?;
        if other {
            self.stored = None;
        }
        if self.stored.is_none() {
            self.stored = Some(Stored {
                scripts: self.count("jsscript")?,
                blobs: self.count("blob")?,
                modules: self.count("module")?,
                instances: self.count("instance")?,
            });
        }
        Ok(other)
    }

    /// Runs what writes to the index, and notes when it can hold no more, as
    /// on a full disk.
    pub fn writing<T>(&mut self, write: impl FnOnce(&mut Index) -> Result<T>) -> Result<T> {
        let (written, unwritable) = index_db::writing(|| write(self));
        if let (Some(why), Store::Kept(kept)) = (unwritable, &mut self.store) {
            kept.refuse_writes(why);
        }
        written
    }

    pub fn home(&self) -> Home {
        Home {
            path: self
                .conn()
                .path()
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
            reason: match &self.store {
                Store::Kept(kept) => kept.temporary_reason().map(str::to_owned),
                Store::Read(_) => None,
            },
        }
    }

    /// The index at `path` as it is now, for one answer: whatever a builder
    /// adds while the answer is made is not in it, and neither waits for the
    /// other.
    pub fn snapshot(path: &Path) -> Result<Index> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql)?;
        Self::read(connection)
    }

    /// The same for an index in memory, which no other connection can open.
    pub fn copy(&self) -> Result<Index> {
        let mut copy = Connection::open_in_memory().map_err(sql)?;
        let copied = Backup::new(self.conn(), &mut copy).and_then(|backup| backup.step(-1));
        copied.map_err(sql)?;
        Self::read(copy)
    }

    fn read(connection: Connection) -> Result<Index> {
        connection
            .execute_batch("PRAGMA busy_timeout=5000; PRAGMA query_only=ON; BEGIN;")
            .map_err(sql)?;
        let index = Index {
            store: Store::Read(connection),
            stored: None,
        };
        // The first read fixes what the transaction sees.
        index.checkpoint_count()?;
        Ok(index)
    }

    /// Makes SQLite fail as it does on a full disk.
    #[cfg(test)]
    pub fn limit_pages(&self, pages: u32) {
        let limit = format!("PRAGMA max_page_count={pages}");
        self.conn().query_row(&limit, [], |_| Ok(())).unwrap();
    }

    /// Marks an index whose rows are not what this version writes, which no
    /// check of its pages can find, so that its next use builds it again.
    pub(in crate::recording_stream) fn distrust(&self, what: &str) -> StreamError {
        // What an answer reads is read-only, so another connection marks it.
        let connection = self
            .home()
            .path
            .and_then(|path| Connection::open(path).ok());
        index_db::distrust(connection.as_ref().unwrap_or(self.conn()));
        StreamError::new(
            Reason::Index,
            format!("{what}, so the index is built again from the recording. Try again."),
        )
    }
}
