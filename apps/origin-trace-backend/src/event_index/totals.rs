//! The whole event store's gap totals, read back from the event index.
use super::refused_executions::{self, RefusedExecutions};
use crate::{
    broker_refusal::{self, RefusalCount},
    error::Result,
    event_window::{self, NamedGap},
    index_db::{Position, SqlResult, Unreadable, unreadable},
};
use rusqlite::Connection;

/// The whole event store's gap totals, with the polling window's rules.
#[derive(Debug, PartialEq)]
pub struct Totals {
    /// The store bytes they cover, from its start: every terminated record.
    pub indexed_to: u64,
    pub sequence_gaps: u64,
    pub sequence_gaps_saturated: bool,
    pub queue_drops: u64,
    pub queue_drops_saturated: bool,
    /// In first-seen order.
    pub named_gaps: Vec<NamedGap>,
    /// In first-seen order.
    pub broker_refusals: Vec<RefusalCount>,
    /// With a last line that is already too long to become a record.
    pub malformed_lines: u64,
    /// Where those lines are.
    pub unreadable: Unreadable,
    /// Every non-blank line the index folded, valid or not.
    pub lines: u64,
    /// Valid or not, records whose session, process and sequence an earlier
    /// record already held. The store keeps the first and refuses traces over
    /// the rest.
    pub duplicate_identities: u64,
    /// The Wasm executions the sample windows refused, of `br_table` and of `call_indirect`.
    pub refused_executions: [RefusedExecutions; 2],
}

/// The gap totals of the indexed prefix `position` names.
pub fn totals(connection: &Connection, position: &Position) -> Result<Totals> {
    let mut sequence_gaps = 0;
    let mut sequence_gaps_saturated = false;
    let streams = connection
        .prepare_cached("SELECT low, high, seen FROM streams")
        .sql()?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)? as u64,
                row.get::<_, i64>(2)? as u64,
            ))
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    for (low, high, seen) in streams {
        // `seen` distinct sequences lie in [low, high], so this never underflows.
        event_window::add(
            &mut sequence_gaps,
            &mut sequence_gaps_saturated,
            high - low - (seen - 1),
        );
    }
    let named_gaps = connection
        .prepare_cached("SELECT category, reason, count FROM named_gaps ORDER BY ordinal")
        .sql()?
        .query_map([], |row| {
            Ok(NamedGap {
                category: row.get(0)?,
                reason: row.get(1)?,
                count: row.get::<_, i64>(2)? as u64,
            })
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    let broker_refusals = connection
        .prepare_cached("SELECT category, reason, count FROM broker_refusals ORDER BY ordinal")
        .sql()?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? as u64,
            ))
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?
        .into_iter()
        .filter_map(|(category, reason, count)| {
            let reason = broker_refusal::REASONS
                .into_iter()
                .find(|known| *known == reason)?;
            Some(RefusalCount {
                category,
                reason,
                count,
            })
        })
        .collect();
    let (queue_drops, queue_drops_saturated, malformed_lines, lines, duplicate_identities) =
        connection
            .query_row(
                "SELECT drops, drops_saturated, malformed, lines, duplicates FROM totals WHERE id = 0",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, bool>(1)?,
                        row.get::<_, i64>(2)? as u64,
                        row.get::<_, i64>(3)? as u64,
                        row.get::<_, i64>(4)? as u64,
                    ))
                },
            )
            .sql()?;
    Ok(Totals {
        indexed_to: position.indexed_to,
        sequence_gaps,
        sequence_gaps_saturated,
        queue_drops,
        queue_drops_saturated,
        named_gaps,
        broker_refusals,
        malformed_lines: malformed_lines + u64::from(position.long_line),
        unreadable: Unreadable::read(connection, position, unreadable::LINE | unreadable::INVALID)?,
        lines,
        duplicate_identities,
        refused_executions: refused_executions::read(connection)?,
    })
}
