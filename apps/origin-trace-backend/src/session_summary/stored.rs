//! The stored counts the answer lists, read at one position of the index.
use super::header_coverage::OPEN;
use super::refusals::{DISK_RESERVE, KEPT_BODIES, NO_ANSWER};
use super::worker_answers::{Unrecorded, unrecorded};
use super::{FRAME_TYPES, FRAMES, SESSIONS, count_named, counts_named, data_urls};
use crate::{
    error::Result,
    event_index::{self, Totals},
    index_db::{Position, SqlResult},
    request_tabs,
    session_completeness::{DataUrls, ExclusionCount, ExclusionRecords, Files},
    websocket::store::{self, Facts},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

/// The stored counts the answer lists, read at one position of the index.
pub(super) struct Stored {
    pub(super) totals: Totals,
    pub(super) total: u64,
    first: Option<u64>,
    last: Option<u64>,
    by_type: Vec<(String, String, u64)>,
    sessions: Vec<(u64, u64)>,
    sessions_total: u64,
    frames: Vec<Value>,
    frames_total: u64,
    pub(super) exclusions: BTreeMap<u8, u64>,
    /// The capture_exclusion records, by (session, carrier, process): the
    /// stream that carries them and the process whose requests they count,
    /// each with its classes and the browser's newest count for each.
    pub(super) exclusion_records: ExclusionRecords,
    /// artifact_capture_failed reasons, most frequent first.
    pub(super) failures: Vec<(String, u64)>,
    pub(super) content: Vec<(String, String, u64)>,
    pub(super) unattributed_blocks: u64,
    pub(super) unattributed_lists: u64,
    pub(super) missing: BTreeMap<String, u64>,
    /// Requests that started and have no recorded end.
    pub(super) open_requests: u64,
    pub(super) request_tabs: Value,
    pub(super) sockets: Facts,
    pub(super) unresolved: BTreeMap<String, u64>,
    pub(super) worker_answers: Unrecorded,
    pub(super) data_urls: DataUrls,
}

/// The bodies whose record says they were kept and whose artifact the receiver
/// then refused for its disk reserve, by `KEPT_BODIES` number.
fn refused_after_reading(connection: &Connection) -> Result<Vec<(i64, u64)>> {
    connection
        .prepare_cached(
            "SELECT body, count(*) FROM artifact_refs WHERE reserve = 1 AND body != 0 GROUP BY body",
        )
        .sql()?
        .query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))
        .sql()?
        .map(|row| row.sql())
        .collect()
}

/// The marked segments of a WebSocket's log that are no loss as far as `files`
/// was read, for the count that stands until `completeness::names` compared every
/// artifact with the list of stored ones: those the list holds, and those that
/// only had no answer, which the verdict's `artifact_answers_missing` leaves open.
fn not_lost(connection: &Connection, files: &Files) -> Result<HashSet<u64>> {
    let marked = store::marked(connection)?;
    let mut found = HashSet::new();
    if !marked.is_empty() {
        let listed = files.artifact_store.scan.ids.as_slice().iter();
        found.extend(listed.filter(|id| marked.contains_key(id)));
        let open = marked.iter().filter(|(_, reason)| *reason == NO_ANSWER);
        found.extend(open.map(|(id, _)| id));
    }
    Ok(found)
}

/// Counts them with the bodies whose own record names the reserve, so a body
/// counts the same whichever record says it was refused.
fn add_late_refusals(content: &mut Vec<(String, String, u64)>, late: &[(i64, u64)]) {
    for (number, count) in late {
        let Some((_, kind)) = KEPT_BODIES.iter().find(|(body, _)| body == number) else {
            continue;
        };
        match content
            .iter_mut()
            .find(|(category, reason, _)| category == kind && reason == DISK_RESERVE)
        {
            Some(entry) => entry.2 = entry.2.saturating_add(*count),
            None => content.push(((*kind).into(), DISK_RESERVE.into(), *count)),
        }
    }
    content.sort();
}

impl Stored {
    pub(super) fn empty() -> Self {
        Self {
            totals: Totals {
                indexed_to: 0,
                sequence_gaps: 0,
                sequence_gaps_saturated: false,
                queue_drops: 0,
                queue_drops_saturated: false,
                named_gaps: Vec::new(),
                broker_refusals: Vec::new(),
                malformed_lines: 0,
                unreadable: crate::index_db::Unreadable::default(),
                lines: 0,
                duplicate_identities: 0,
                refused_executions: Default::default(),
            },
            total: 0,
            first: None,
            last: None,
            by_type: Vec::new(),
            sessions: Vec::new(),
            sessions_total: 0,
            frames: Vec::new(),
            frames_total: 0,
            exclusions: BTreeMap::new(),
            exclusion_records: ExclusionRecords::new(),
            failures: Vec::new(),
            content: Vec::new(),
            unattributed_blocks: 0,
            unattributed_lists: 0,
            missing: BTreeMap::new(),
            open_requests: 0,
            request_tabs: request_tabs::empty_document(),
            sockets: Facts::default(),
            unresolved: BTreeMap::new(),
            worker_answers: Unrecorded::default(),
            data_urls: DataUrls::default(),
        }
    }

    /// `files` are the session's, whose artifact manifest lies in `artifacts`.
    pub(super) fn read(
        connection: &Connection,
        position: &Position,
        artifacts: &Path,
        files: &Files,
    ) -> Result<Self> {
        let canvas_images = &files.artifact_store.scan.canvas_images;
        let rows = |sql: &str| -> Result<Vec<(String, String, u64)>> {
            connection
                .prepare_cached(sql)
                .sql()?
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as u64))
                })
                .sql()?
                .map(|row| row.sql())
                .collect()
        };
        let number = |sql: &str| -> Result<u64> {
            Ok(connection
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .sql()? as u64)
        };
        let (total, first, last) = connection
            .query_row(
                "SELECT events, first_ns, last_ns FROM totals WHERE id = 0",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, Option<i64>>(1)?.map(|time| time as u64),
                        row.get::<_, Option<i64>>(2)?.map(|time| time as u64),
                    ))
                },
            )
            .sql()?;
        let sessions = connection
            .prepare_cached(&format!(
                "SELECT session, count FROM summary_sessions ORDER BY count DESC, session LIMIT {SESSIONS}"
            ))
            .sql()?
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
            })
            .sql()?
            .map(|row| row.sql())
            .collect::<Result<Vec<_>>>()?;
        let busiest = connection
            .prepare_cached(&format!(
                "SELECT id, session, tab, navigation, frame, count, first_ns, last_ns FROM summary_frames
                 ORDER BY count DESC, session, tab, navigation, frame LIMIT {FRAMES}"
            ))
            .sql()?
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    [1, 2, 3, 4, 5, 6, 7].map(|column| row.get::<_, i64>(column).map(|v| v as u64)),
                ))
            })
            .sql()?
            .map(|row| row.sql())
            .collect::<Result<Vec<_>>>()?;
        let mut frames = Vec::new();
        for (id, columns) in busiest {
            let [session, tab, navigation, frame, count, first, last] =
                columns.map(|value| value.unwrap_or(0));
            let types = connection
                .prepare_cached(&format!(
                    "SELECT type, count FROM summary_frame_types WHERE frame = ?1
                     ORDER BY count DESC, type LIMIT {FRAME_TYPES}"
                ))
                .sql()?
                .query_map([id], |row| {
                    Ok(json!({"type": row.get::<_, String>(0)?,
                        "count": (row.get::<_, i64>(1)? as u64).to_string()}))
                })
                .sql()?
                .map(|row| row.sql())
                .collect::<Result<Vec<_>>>()?;
            let kinds: i64 = connection
                .prepare_cached("SELECT count(*) FROM summary_frame_types WHERE frame = ?1")
                .sql()?
                .query_row([id], |row| row.get(0))
                .sql()?;
            frames.push(json!({
                "session_id": session.to_string(),
                "tab_id": tab,
                "navigation_id": navigation.to_string(),
                "frame_id": frame.to_string(),
                "count": count.to_string(),
                "first_time_ns": first.to_string(),
                "last_time_ns": last.to_string(),
                "types_omitted": (kinds as usize).saturating_sub(types.len()),
                "types": types,
            }));
        }
        let mut exclusions = BTreeMap::new();
        let (mut unattributed_blocks, mut unattributed_lists) = (0u64, 0u64);
        let newest = connection
            .prepare_cached("SELECT kind, class, count FROM summary_newest")
            .sql()?
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, u8>(1)?,
                    row.get::<_, i64>(2)? as u64,
                ))
            })
            .sql()?
            .map(|row| row.sql())
            .collect::<Result<Vec<_>>>()?;
        for (kind, class, count) in newest {
            let total = match kind {
                0 => exclusions.entry(class).or_default(),
                1 => &mut unattributed_blocks,
                _ => &mut unattributed_lists,
            };
            *total = total.saturating_add(count);
        }
        let mut exclusion_records = ExclusionRecords::new();
        for (session, carrier, process, class, count) in connection
            .prepare_cached(
                "SELECT session, carrier, process, class, count FROM exclusion_records
                 ORDER BY session, carrier, process, class",
            )
            .sql()?
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, u8>(3)?,
                    row.get::<_, i64>(4)? as u64,
                ))
            })
            .sql()?
            .map(|row| row.sql())
            .collect::<Result<Vec<_>>>()?
        {
            if let Some((class, unit)) = super::exclusion_class(class) {
                exclusion_records
                    .entry((session, carrier, process))
                    .or_default()
                    .push(ExclusionCount { class, unit, count });
            }
        }
        let refusals =
            rows("SELECT category, reason, count FROM summary_refusals ORDER BY category, reason")?;
        let mut failures = refusals
            .iter()
            .filter(|(category, ..)| category == "artifact")
            .map(|(_, reason, count)| (reason.clone(), *count))
            .collect::<Vec<_>>();
        failures.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut content = refusals
            .into_iter()
            .filter(|(category, ..)| category != "artifact")
            .collect::<Vec<_>>();
        add_late_refusals(&mut content, &refused_after_reading(connection)?);
        let unresolved = counts_named(connection, "unresolved:")?;
        Ok(Self {
            totals: event_index::totals(connection, position)?,
            total,
            first,
            last,
            by_type: rows(
                "SELECT category, type, count FROM summary_types ORDER BY count DESC, category, type",
            )?,
            sessions,
            sessions_total: number("SELECT count(*) FROM summary_sessions")?,
            frames,
            frames_total: number("SELECT count(*) FROM summary_frames")?,
            exclusions,
            exclusion_records,
            failures,
            content,
            unattributed_blocks,
            unattributed_lists,
            missing: counts_named(connection, "missing:")?,
            open_requests: count_named(connection, OPEN)?,
            request_tabs: request_tabs::document(connection, &unresolved)?,
            sockets: store::facts(connection, &not_lost(connection, files)?)?,
            unresolved,
            worker_answers: unrecorded(connection)?,
            data_urls: data_urls::count(connection, artifacts, canvas_images)?,
        })
    }

    pub(super) fn count(&self, kind: &str) -> u64 {
        self.by_type
            .iter()
            .filter(|(_, name, _)| name == kind)
            .map(|(_, _, count)| count)
            .sum()
    }

    pub(super) fn events_document(&self, position: &Position, scope: &str) -> Value {
        let totals = &self.totals;
        json!({
            "scope": scope,
            "scan_start": "0",
            "scan_end": position.indexed_to.to_string(),
            "store_end": position.file_end.to_string(),
            "total": self.total.to_string(),
            "first_time_ns": self.first.map(|time| time.to_string()),
            "last_time_ns": self.last.map(|time| time.to_string()),
            "by_type": self.by_type.iter().map(|(category, kind, count)| json!({
                "category": category, "type": kind, "count": count.to_string()
            })).collect::<Vec<_>>(),
            "sessions": self.sessions.iter().map(|(session, count)| json!({
                "session_id": session.to_string(), "count": count.to_string()
            })).collect::<Vec<_>>(),
            "sessions_omitted": (self.sessions_total as usize).saturating_sub(self.sessions.len()),
            "frames": self.frames,
            "frames_omitted": (self.frames_total as usize).saturating_sub(self.frames.len()),
            "malformed_lines": totals.malformed_lines.to_string(),
            "sequence_gaps": totals.sequence_gaps.to_string(),
            "sequence_gaps_saturated": totals.sequence_gaps_saturated,
            "queue_drops": totals.queue_drops.to_string(),
            "queue_drops_saturated": totals.queue_drops_saturated,
            "named_gaps": totals.named_gaps.iter().map(|gap| json!({
                "category": gap.category, "reason": gap.reason, "count": gap.count.to_string()
            })).collect::<Vec<_>>(),
            "broker_refusals": crate::broker_refusal::counts_json(&totals.broker_refusals),
        })
    }
}
