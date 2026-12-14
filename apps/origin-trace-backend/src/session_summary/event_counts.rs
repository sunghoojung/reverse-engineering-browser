//! Event counts by type, session and frame, folded as records arrive.
use super::clamp;
use crate::{
    error::Result,
    event_window,
    index_db::{self, SqlResult},
};
use rusqlite::{Transaction, params};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
struct Frame {
    count: u64,
    first: u64,
    last: u64,
    types: HashMap<String, u64>,
}

/// One fold's events by type, session and frame, added to the stored counts
/// in `write`.
#[derive(Default)]
pub(super) struct EventCounts {
    total: u64,
    first: Option<u64>,
    last: Option<u64>,
    by_type: HashMap<(String, String), u64>,
    sessions: HashMap<u64, u64>,
    frames: HashMap<(u64, u64, u64, u64), Frame>,
}
impl EventCounts {
    pub(super) fn record(&mut self, event: &Value) {
        let number = |key: &str| event_window::unsigned(&event[key]).unwrap_or(0);
        let time = number("monotonic_time_ns");
        let kind = event["type"].as_str().unwrap_or("").to_owned();
        self.total += 1;
        self.first = Some(self.first.map_or(time, |first| first.min(time)));
        self.last = Some(self.last.map_or(time, |last| last.max(time)));
        *self
            .by_type
            .entry((
                event["category"].as_str().unwrap_or("").to_owned(),
                kind.clone(),
            ))
            .or_default() += 1;
        *self.sessions.entry(number("session_id")).or_default() += 1;
        let key = (
            number("session_id"),
            number("tab_id"),
            number("navigation_id"),
            number("frame_id"),
        );
        let frame = self.frames.entry(key).or_insert_with(|| Frame {
            first: time,
            last: time,
            ..Default::default()
        });
        frame.count += 1;
        frame.first = frame.first.min(time);
        frame.last = frame.last.max(time);
        *frame.types.entry(kind).or_default() += 1;
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        let (Some(first), Some(last)) = (self.first, self.last) else {
            return Ok(());
        };
        transaction
            .prepare_cached(
                "UPDATE totals SET events = events + ?1,
                    first_ns = min(coalesce(first_ns, ?2), ?2), last_ns = max(coalesce(last_ns, ?3), ?3)
                 WHERE id = 0",
            )
            .sql()?
            .execute(params![clamp(self.total), clamp(first), clamp(last)])
            .sql()?;
        for ((category, kind), count) in self.by_type.drain() {
            transaction
                .prepare_cached(
                    "INSERT INTO summary_types(category, type, count) VALUES (?1, ?2, ?3)
                     ON CONFLICT(category, type) DO UPDATE SET count = count + excluded.count",
                )
                .sql()?
                .execute(params![category, kind, clamp(count)])
                .sql()?;
        }
        for (session, count) in self.sessions.drain() {
            transaction
                .prepare_cached(
                    "INSERT INTO summary_sessions(session, count) VALUES (?1, ?2)
                     ON CONFLICT(session) DO UPDATE SET count = count + excluded.count",
                )
                .sql()?
                .execute(params![index_db::key(session), clamp(count)])
                .sql()?;
        }
        for ((session, tab, navigation, frame), stats) in self.frames.drain() {
            let id: i64 = transaction
                .prepare_cached(
                    "INSERT INTO summary_frames(session, tab, navigation, frame, count, first_ns, last_ns)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(session, tab, navigation, frame) DO UPDATE SET
                        count = count + excluded.count, first_ns = min(first_ns, excluded.first_ns),
                        last_ns = max(last_ns, excluded.last_ns)
                     RETURNING id",
                )
                .sql()?
                .query_row(
                    params![
                        index_db::key(session),
                        index_db::key(tab),
                        index_db::key(navigation),
                        index_db::key(frame),
                        clamp(stats.count),
                        clamp(stats.first),
                        clamp(stats.last)
                    ],
                    |row| row.get(0),
                )
                .sql()?;
            for (kind, count) in stats.types {
                transaction
                    .prepare_cached(
                        "INSERT INTO summary_frame_types(frame, type, count) VALUES (?1, ?2, ?3)
                         ON CONFLICT(frame, type) DO UPDATE SET count = count + excluded.count",
                    )
                    .sql()?
                    .execute(params![id, kind, clamp(count)])
                    .sql()?;
            }
        }
        Ok(())
    }
}
