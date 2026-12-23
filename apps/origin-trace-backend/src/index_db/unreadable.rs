//! The lines of a store an index could not read. Each is left out on its own:
//! the records before and after it are indexed, and what a reader could not
//! see is named by its byte range, from the table `unreadable` every index has.
use super::{Position, SqlResult};
use crate::error::Result;
use rusqlite::{Connection, Transaction, params};

/// Ranges an answer names; it counts the rest.
const NAMED: usize = 3;

/// Why a line was left out, as a bit so that a reader can ask for several.
/// A line that is too long or no valid record: nothing reads it.
pub const LINE: i64 = 1;
/// A record that repeats the identity of an earlier one, which stays.
pub const DUPLICATE: i64 = 2;
/// A record that fails the event schema, which only a trace still reads.
pub const INVALID: i64 = 4;
/// A gap record whose marker cannot be read, which only a trace needs.
pub const MARKER: i64 = 8;

pub const TOO_LONG: &str = "longer than any record";
pub const NOT_A_RECORD: &str = "not a valid record";
pub const CUT_OFF: &str = "the last line, cut off before its end";

/// Records that the line at `[start, end)` was left out, and why. The first
/// reason of a line stands.
pub fn leave_out(
    transaction: &Transaction<'_>,
    (start, end): (u64, u64),
    kind: i64,
    reason: &str,
) -> Result<()> {
    transaction
        .prepare_cached(
            "INSERT INTO unreadable(start, end, kind, reason) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(start) DO UPDATE SET kind = kind | excluded.kind",
        )
        .sql()?
        .execute(params![start as i64, end as i64, kind, reason])
        .sql()?;
    Ok(())
}

/// How many lines a store has that its index left out, and the first of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unreadable {
    pub lines: u64,
    /// `[start, end)` and the reason, in store order, at most `NAMED`.
    pub first: Vec<(u64, u64, String)>,
}

impl Unreadable {
    /// The lines an index that stands at `position` left out for any of
    /// `kinds`, and the store's last line when it is already too long to be a
    /// record.
    pub fn read(connection: &Connection, position: &Position, kinds: i64) -> Result<Self> {
        let lines: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM unreadable WHERE kind & ?1 != 0",
                [kinds],
                |row| row.get(0),
            )
            .sql()?;
        let first = if lines == 0 {
            Vec::new()
        } else {
            connection
                .prepare_cached(
                    "SELECT start, end, reason FROM unreadable WHERE kind & ?1 != 0
                     ORDER BY start LIMIT ?2",
                )
                .sql()?
                .query_map([kinds, NAMED as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, i64>(1)? as u64,
                        row.get(2)?,
                    ))
                })
                .sql()?
                .collect::<rusqlite::Result<_>>()
                .sql()?
        };
        let mut found = Self {
            lines: lines as u64,
            first,
        };
        if position.long_line && kinds & LINE != 0 {
            found.push(position.indexed_to, position.file_end, TOO_LONG);
        }
        Ok(found)
    }

    /// Adds a line the index has not folded because no newline ends it.
    pub fn push(&mut self, start: u64, end: u64, reason: &str) {
        self.lines += 1;
        if self.first.len() < NAMED {
            self.first.push((start, end, reason.to_owned()));
        }
    }

    /// Where the lines are, such as "bytes 10 to 5000 (longer than any
    /// record) and 2 more". The end is the offset after the line.
    pub fn places(&self) -> String {
        let named = self
            .first
            .iter()
            .map(|(start, end, reason)| format!("bytes {start} to {end} ({reason})"))
            .collect::<Vec<_>>()
            .join(", ");
        match self.lines - self.first.len() as u64 {
            0 => named,
            more => format!("{named} and {more} more"),
        }
    }

    /// The lines as a sentence about `store`, or None when there are none.
    pub fn sentence(&self, store: &str) -> Option<String> {
        let lines = match self.lines {
            0 => return None,
            1 => "1 line".to_owned(),
            lines => format!("{lines} lines"),
        };
        Some(format!(
            "{lines} of {store} cannot be read: {}",
            self.places()
        ))
    }
}
