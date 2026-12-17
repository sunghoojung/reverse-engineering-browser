//! The browser's end records and what each stream's stored records add up to,
//! read back from the event index for the session's completeness verdict.
use crate::{
    capture_end::{self, StreamEnd},
    error::Result,
    index_db::SqlResult,
};
use rusqlite::{Connection, params};

/// The broker's own stream, which holds refusals and no producer's records.
const BROKER_PROCESS: i64 = 0xffff_ffff;

/// A stream the browser reported the end of, and what the store holds of it.
#[derive(Debug, PartialEq, Eq)]
pub struct ReportedStream {
    pub session: u64,
    pub end: StreamEnd,
    /// How many end records named this stream; more than one means the
    /// newest was kept.
    pub records: u64,
    /// Sequences inside `[first, last]` that a stored event or a stored gap
    /// marker holds.
    pub stored: u64,
}

impl ReportedStream {
    /// Sequence numbers neither stored nor accounted for by the producer's own
    /// counts: events that were issued and are not in the store. Saturating,
    /// so a producer that over-counts reads as none missing, never as a
    /// negative loss.
    pub fn missing(&self) -> u64 {
        u64::try_from(
            u128::from(self.end.issued())
                .saturating_sub(u128::from(self.stored))
                .saturating_sub(self.end.explained()),
        )
        .unwrap_or(u64::MAX)
    }
}

/// A stream the store holds records of and the browser never reported the end of.
#[derive(Debug, PartialEq, Eq)]
pub struct UnreportedStream {
    pub session: u64,
    pub process: u32,
    /// Sequence numbers absent inside the stored ones, which a producer that
    /// burns numbers for something other than events also leaves.
    pub holes: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ends {
    pub reported: Vec<ReportedStream>,
    pub unreported: Vec<UnreportedStream>,
}

/// Every stream's end record and every stream with none, in identity order.
pub fn ends(connection: &Connection) -> Result<Ends> {
    let rows = connection
        .prepare_cached(
            "SELECT session, process, first, last, drops, burned, refused, unpublished, reason, records
             FROM capture_ends ORDER BY session, process",
        )
        .sql()?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)?,
                [2, 3, 4, 5, 6, 7].map(|at| row.get::<_, i64>(at).unwrap_or(0) as u64),
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)? as u64,
            ))
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    let mut reported = Vec::new();
    for (session, process, [first, last, drops, burned, refused, unpublished], reason, records) in
        rows
    {
        let range = params![session as i64, process, first as i64, last as i64];
        let stored: i64 = connection
            .prepare_cached(
                "SELECT (SELECT COUNT(*) FROM events WHERE session = ?1 AND process = ?2
                            AND sequence BETWEEN ?3 AND ?4)
                      + (SELECT COUNT(*) FROM gap_sequences WHERE session = ?1 AND process = ?2
                            AND sequence BETWEEN ?3 AND ?4)",
            )
            .sql()?
            .query_row(range, |row| row.get(0))
            .sql()?;
        reported.push(ReportedStream {
            session,
            end: StreamEnd {
                process: process as u32,
                first,
                last,
                drops,
                burned,
                refused,
                unpublished,
                reason: (reason as usize)
                    .checked_sub(1)
                    .filter(|place| *place < capture_end::REASONS.len())
                    .unwrap_or(0),
            },
            records,
            stored: stored as u64,
        });
    }
    let unreported = connection
        .prepare_cached(
            "SELECT s.session, s.process, s.low, s.high, s.seen FROM streams s
             WHERE s.process != ?1 AND NOT EXISTS
                 (SELECT 1 FROM capture_ends e WHERE e.session = s.session AND e.process = s.process)
             ORDER BY s.session, s.process",
        )
        .sql()?
        .query_map([BROKER_PROCESS], |row| {
            let (low, high, seen) = (
                row.get::<_, i64>(2)? as u64,
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)? as u64,
            );
            Ok(UnreportedStream {
                session: row.get::<_, i64>(0)? as u64,
                process: row.get::<_, i64>(1)? as u32,
                // `seen` distinct sequences lie in [low, high].
                holes: high.saturating_sub(low).saturating_sub(seen.saturating_sub(1)),
            })
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    Ok(Ends {
        reported,
        unreported,
    })
}
