//! Folding store lines into index rows: event identities, gap totals, the
//! summary's counts and debugger threads; edges by source; profiles by root.
use super::{Event, PROFILE_BYTES, RECORD_BYTES, edge, event, number, refused_executions};
use crate::{
    broker_refusal::{self, RefusalCount},
    error::Result,
    event_window,
    index_db::{
        self, SqlResult, leave_out,
        unreadable::{self, NOT_A_RECORD, TOO_LONG},
    },
    origin_trace::Reference,
    session_summary, websocket,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use std::collections::{HashMap, hash_map::Entry};

/// `kind` of an indexed event: another type, a `js_invocation_settle`, which
/// value flow reads by renderer stream, or one of the record types the flow
/// graph folds (`flow_graph::TYPES`), which it reads by session.
const OTHER: i64 = 0;
const SETTLE: i64 = 1;
const FLOW: i64 = 2;

/// One stream's sequence bounds and how many distinct sequences it holds.
#[derive(Clone, Copy)]
struct Stream {
    low: u64,
    high: u64,
    seen: u64,
}

/// Folds event lines into identity rows, the gap totals and the summary's
/// counts. Totals change in memory during one fold and are written back in
/// `finish`, so they commit with the position they describe; `begin` drops
/// what a failed fold left.
#[derive(Default)]
pub(super) struct EventFold {
    streams: HashMap<(i64, i64), Stream>,
    named: Vec<((String, String), u64)>,
    refusals: Vec<RefusalCount>,
    drops: u64,
    drops_saturated: bool,
    malformed: u64,
    /// Non-blank lines folded, whatever they hold.
    lines: u64,
    /// Records whose identity an earlier record held.
    duplicates: u64,
    summary: session_summary::Fold,
}

impl EventFold {
    fn stream(&mut self, transaction: &Transaction<'_>, key: (i64, i64)) -> Result<&mut Stream> {
        Ok(match self.streams.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let stored = transaction
                    .prepare_cached(
                        "SELECT low, high, seen FROM streams WHERE session = ?1 AND process = ?2",
                    )
                    .sql()?
                    .query_row(params![key.0, key.1], |row| {
                        Ok(Stream {
                            low: row.get::<_, i64>(0)? as u64,
                            high: row.get::<_, i64>(1)? as u64,
                            seen: row.get::<_, i64>(2)? as u64,
                        })
                    })
                    .optional()
                    .sql()?;
                entry.insert(stored.unwrap_or(Stream {
                    low: u64::MAX,
                    high: 0,
                    seen: 0,
                }))
            }
        })
    }

    /// Counts one sequence of a stream as the window does: bounds widen, and
    /// a sequence no earlier record of the stream held is one more seen.
    fn sequence(
        &mut self,
        transaction: &Transaction<'_>,
        reference: &Reference,
        fresh: bool,
    ) -> Result<()> {
        let key = (number(&reference.0), i64::from(reference.1));
        let sequence = number(&reference.2) as u64;
        let stream = self.stream(transaction, key)?;
        stream.low = stream.low.min(sequence);
        stream.high = stream.high.max(sequence);
        stream.seen += u64::from(fresh);
        Ok(())
    }

    fn gap(
        &mut self,
        transaction: &Transaction<'_>,
        reference: &Reference,
        event: &Value,
    ) -> Result<()> {
        let identity = params![
            number(&reference.0),
            i64::from(reference.1),
            number(&reference.2)
        ];
        // A marker shares the last event's identity, so it is seldom a new sequence.
        let known = transaction
            .prepare_cached(
                "SELECT 1 FROM events WHERE session = ?1 AND process = ?2 AND sequence = ?3",
            )
            .sql()?
            .exists(identity)
            .sql()?;
        let fresh = !known
            && transaction
                .prepare_cached(
                    "INSERT OR IGNORE INTO gap_sequences(session, process, sequence) VALUES (?1, ?2, ?3)",
                )
                .sql()?
                .execute(identity)
                .sql()?
                == 1;
        self.sequence(transaction, reference, fresh)?;
        event_window::add(
            &mut self.drops,
            &mut self.drops_saturated,
            event_window::dropped_records(event),
        );
        if let Some(named) = event_window::named_gap(event) {
            match self.named.iter_mut().find(|(pair, _)| *pair == *named) {
                Some((_, count)) => *count += 1,
                None => self.named.push((*named, 1)),
            }
        }
        Ok(())
    }

    fn record(
        &mut self,
        transaction: &Transaction<'_>,
        reference: &Reference,
        event: &Value,
        start: u64,
        end: u64,
        counted: bool,
    ) -> Result<()> {
        let identity = params![
            number(&reference.0),
            i64::from(reference.1),
            number(&reference.2)
        ];
        let duplicate = transaction
            .prepare_cached(
                "SELECT 1 FROM events WHERE session = ?1 AND process = ?2 AND sequence = ?3",
            )
            .sql()?
            .exists(identity)
            .sql()?;
        if duplicate {
            self.duplicates += 1;
            if counted {
                self.sequence(transaction, reference, false)?;
            }
            return leave_out(
                transaction,
                (start, end),
                unreadable::DUPLICATE,
                "it repeats the identity of an earlier record",
            );
        }
        if counted {
            let after_marker = transaction
                .prepare_cached(
                    "SELECT 1 FROM gap_sequences WHERE session = ?1 AND process = ?2 AND sequence = ?3",
                )
                .sql()?
                .exists(identity)
                .sql()?;
            self.sequence(transaction, reference, !after_marker)?;
        }
        let request = event["request_id"].as_str().map_or(0, number);
        let kind = match event["type"].as_str() {
            Some("js_invocation_settle") => SETTLE,
            Some(kind) if crate::flow_graph::TYPES.contains(&kind) => FLOW,
            _ => OTHER,
        };
        transaction
            .prepare_cached(
                "INSERT INTO events(start, end, session, process, sequence, request, kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .sql()?
            .execute(params![
                start as i64,
                end as i64,
                number(&reference.0),
                i64::from(reference.1),
                number(&reference.2),
                request,
                kind
            ])
            .sql()?;
        // Only a record the store holds once counts as an end: a replayed
        // line is damage, and must not be counted as a second span.
        if counted {
            stream_end(transaction, event, reference, start)?;
            let (session, process) = (number(&reference.0), i64::from(reference.1));
            refused_executions::record(transaction, event, session, process)?;
        }
        Ok(())
    }
}

fn identifier(value: &Value) -> i64 {
    value.as_str().map_or(0, number)
}

/// An artifact a valid event names in its header is an artifact the browser
/// meant to store, so its id is kept for the manifest to be compared with. A
/// `artifact_capture_failed` event is the browser's own account that the
/// artifact is not stored, and says so, unless it says only that the receiver
/// had not answered yet when the capture ended. A body the receiver refused after the
/// browser had read it has a record that says it was kept, so that record and
/// the failure are joined here by the artifact both name.
fn artifact_ref(transaction: &Transaction<'_>, event: &Value) -> Result<()> {
    let artifact = identifier(&event["artifact_id"]);
    if artifact == 0 {
        return Ok(());
    }
    let failed = event["type"] == "artifact_capture_failed";
    let reserve = failed && crate::session_summary::names_disk_reserve(event);
    let unanswered = failed && crate::session_summary::names_no_answer(event);
    let body = crate::session_summary::kept_body(event);
    transaction
        .prepare_cached(
            "INSERT INTO artifact_refs(artifact, failed, body, reserve, unanswered)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(artifact) DO UPDATE SET failed = max(failed, excluded.failed),
                 body = max(body, excluded.body), reserve = max(reserve, excluded.reserve),
                 unanswered = unanswered + excluded.unanswered",
        )
        .sql()?
        .execute(params![artifact, failed, body, reserve, unanswered])
        .sql()?;
    Ok(())
}

/// A valid debugger observation counts for its native frame, and a request a
/// worker started counts for that worker; each keeps its newest record.
fn thread_record(transaction: &Transaction<'_>, event: &Value, start: u64) -> Result<()> {
    let kind = event["type"].as_str().unwrap_or("");
    let (session, process) = (
        identifier(&event["session_id"]),
        event["process_id"].as_i64().unwrap_or(0),
    );
    let sequence = identifier(&event["sequence_number"]);
    if let Some(position) = crate::debugger_observation::TYPES
        .iter()
        .position(|known| *known == kind)
    {
        if crate::debugger_observation::decode(event).is_none() {
            return Ok(());
        }
        let frame = identifier(&event["frame_id"]);
        transaction
            .prepare_cached(
                "INSERT INTO observed_kinds(session, process, frame, kind, records)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(session, process, frame, kind) DO UPDATE SET records = records + 1",
            )
            .sql()?
            .execute(params![session, process, frame, position as i64])
            .sql()?;
        transaction
            .prepare_cached(
                "INSERT INTO observed_frames(session, process, frame, records, last_sequence, last_start)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5)
                 ON CONFLICT(session, process, frame) DO UPDATE SET records = records + 1,
                     last_sequence = excluded.last_sequence, last_start = excluded.last_start",
            )
            .sql()?
            .execute(params![session, process, frame, sequence, start as i64])
            .sql()?;
    } else if kind == "request_initiated"
        && let Some(worker @ 17..=19) = event["loader_kind"].as_i64()
    {
        transaction
            .prepare_cached(
                "INSERT INTO workers(process, context, session, kind, requests, last_sequence, last_start)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)
                 ON CONFLICT(process, context) DO UPDATE SET session = excluded.session,
                     kind = excluded.kind, requests = requests + 1,
                     last_sequence = excluded.last_sequence, last_start = excluded.last_start",
            )
            .sql()?
            .execute(params![process, identifier(&event["frame_id"]), session, worker, sequence, start as i64])
            .sql()?;
    }
    Ok(())
}

/// Every valid end record is kept as its own span: one row per record, so a
/// stream with several spans, or one restated after a stall, is checked span
/// by span and never by the last record alone.
fn stream_end(
    transaction: &Transaction<'_>,
    event: &Value,
    reference: &Reference,
    start: u64,
) -> Result<()> {
    let Some(end) = crate::capture_end::decode(event) else {
        return Ok(());
    };
    // The payload numbers reasons from 1.
    let reason = end.reason as i64 + 1;
    transaction
        .prepare_cached(
            "INSERT INTO capture_end_spans(start, session, process, carrier, sequence, first, last,
                 drops, burned, refused, unpublished, excluded, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .sql()?
        .execute(params![
            start as i64,
            identifier(&event["session_id"]),
            i64::from(end.process),
            i64::from(reference.1),
            number(&reference.2),
            index_db::key(end.first),
            index_db::key(end.last),
            index_db::key(end.drops),
            index_db::key(end.burned),
            index_db::key(end.refused),
            index_db::key(end.unpublished),
            index_db::key(end.excluded),
            reason
        ])
        .sql()?;
    Ok(())
}

/// A renderer that ran out of its observation budget leaves one named gap.
fn budget_gap(transaction: &Transaction<'_>, event: &Value, start: u64) -> Result<()> {
    if event_window::named_gap(event).is_some_and(|named| {
        named.0 == "runtime" && named.1 == crate::debugger_observation::BUDGET_REASON
    }) {
        transaction
            .prepare_cached(
                "INSERT INTO observation_budget_gaps(start, session, process, frame, sequence)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .sql()?
            .execute(params![
                start as i64,
                identifier(&event["session_id"]),
                event["process_id"].as_i64().unwrap_or(0),
                identifier(&event["frame_id"]),
                identifier(&event["sequence_number"])
            ])
            .sql()?;
    }
    Ok(())
}

impl index_db::Fold for EventFold {
    fn begin(&mut self) {
        *self = Self::default();
    }

    fn line(
        &mut self,
        transaction: &Transaction<'_>,
        line: &[u8],
        start: u64,
        end: u64,
    ) -> Result<()> {
        if blank(line, RECORD_BYTES) {
            return Ok(());
        }
        // The totals skip what the polling window skips: a line that is not a
        // valid event counts as unreadable, though a trace still reads it.
        let counted = |event: &Value| crate::app::validate_event(event).is_ok();
        self.lines += 1;
        match event(line) {
            Ok(Event::Record(reference, event)) => {
                let counted = counted(&event);
                if !counted {
                    self.malformed += 1;
                    let kind = unreadable::INVALID;
                    leave_out(transaction, (start, end), kind, NOT_A_RECORD)?;
                } else {
                    self.summary.record(&event);
                    artifact_ref(transaction, &event)?;
                    websocket::store::fold(transaction, &event)?;
                    thread_record(transaction, &event, start)?;
                    if let Some((category, reason)) = broker_refusal::reason(&event) {
                        broker_refusal::count(&mut self.refusals, category, reason, 1);
                    }
                }
                self.record(transaction, &reference, &event, start, end, counted)
            }
            Ok(Event::Gap {
                reference,
                event,
                drop,
            }) => {
                if counted(&event) {
                    self.summary.record(&event);
                    artifact_ref(transaction, &event)?;
                    websocket::store::fold(transaction, &event)?;
                    self.gap(transaction, &reference, &event)?;
                    budget_gap(transaction, &event, start)?;
                } else {
                    self.malformed += 1;
                    let kind = unreadable::INVALID;
                    leave_out(transaction, (start, end), kind, NOT_A_RECORD)?;
                }
                match drop {
                    Ok(Some((session, process))) => {
                        transaction
                            .prepare_cached(
                                "INSERT INTO markers(session, process, count) VALUES (?1, ?2, 1)
                                 ON CONFLICT(session, process) DO UPDATE SET count = count + 1",
                            )
                            .sql()?
                            .execute(params![number(&session), i64::from(process)])
                            .sql()?;
                        Ok(())
                    }
                    Ok(None) => Ok(()),
                    Err(_) => leave_out(
                        transaction,
                        (start, end),
                        unreadable::MARKER,
                        "its queue-drop marker is malformed",
                    ),
                }
            }
            Err(_) => {
                self.malformed += 1;
                unread(transaction, line, RECORD_BYTES, start, end)
            }
        }
    }

    fn finish(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for ((session, process), stream) in self.streams.drain() {
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO streams(session, process, low, high, seen)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .sql()?
                .execute(params![
                    session,
                    process,
                    stream.low as i64,
                    stream.high as i64,
                    stream.seen as i64
                ])
                .sql()?;
        }
        // New pairs take the next ordinal, so the table keeps first-seen order.
        for ((category, reason), count) in self.named.drain(..) {
            transaction
                .prepare_cached(
                    "INSERT INTO named_gaps(category, reason, count) VALUES (?1, ?2, ?3)
                     ON CONFLICT(category, reason) DO UPDATE SET count = count + excluded.count",
                )
                .sql()?
                .execute(params![category, reason, count as i64])
                .sql()?;
        }
        for refusal in self.refusals.drain(..) {
            transaction
                .prepare_cached(
                    "INSERT INTO broker_refusals(category, reason, count) VALUES (?1, ?2, ?3)
                     ON CONFLICT(category, reason) DO UPDATE SET count = count + excluded.count",
                )
                .sql()?
                .execute(params![
                    refusal.category,
                    refusal.reason,
                    refusal.count as i64
                ])
                .sql()?;
        }
        let (drops, saturated, malformed): (i64, bool, i64) = transaction
            .query_row(
                "SELECT drops, drops_saturated, malformed FROM totals WHERE id = 0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .sql()?;
        let (mut drops, mut saturated) = (drops as u64, saturated);
        event_window::add(&mut drops, &mut saturated, self.drops);
        transaction
            .execute(
                "UPDATE totals SET drops = ?1, drops_saturated = ?2, malformed = ?3,
                     lines = lines + ?4, duplicates = duplicates + ?5 WHERE id = 0",
                params![
                    drops as i64,
                    saturated || self.drops_saturated,
                    (malformed as u64).saturating_add(self.malformed) as i64,
                    index_db::key(self.lines),
                    index_db::key(self.duplicates)
                ],
            )
            .sql()?;
        self.summary.write(transaction)?;
        *self = Self::default();
        Ok(())
    }
}

/// A line with nothing on it. A line past the record limit is damage whatever
/// it holds, and only its first bytes may be here.
fn blank(line: &[u8], limit: usize) -> bool {
    line.len() <= limit && line.iter().all(u8::is_ascii_whitespace)
}

/// Leaves out a line no record was read from.
fn unread(
    transaction: &Transaction<'_>,
    line: &[u8],
    limit: usize,
    start: u64,
    end: u64,
) -> Result<()> {
    let reason = if line.len() > limit {
        TOO_LONG
    } else {
        NOT_A_RECORD
    };
    leave_out(transaction, (start, end), unreadable::LINE, reason)
}

pub(super) fn fold_edge(
    transaction: &rusqlite::Transaction<'_>,
    line: &[u8],
    start: u64,
    end: u64,
) -> Result<()> {
    if blank(line, RECORD_BYTES) {
        return Ok(());
    }
    let Ok((source, _)) = edge(line) else {
        return unread(transaction, line, RECORD_BYTES, start, end);
    };
    transaction
        .prepare_cached(
            "INSERT INTO edges(start, end, session, process, sequence) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .sql()?
        .execute(params![
            start as i64,
            end as i64,
            number(&source.0),
            i64::from(source.1),
            number(&source.2)
        ])
        .sql()?;
    Ok(())
}

/// Indexes one profile by its request root. A lookup that finds no profile
/// names the lines left out here, since one of them may have held it.
pub(super) fn fold_profile(
    transaction: &rusqlite::Transaction<'_>,
    line: &[u8],
    start: u64,
    end: u64,
) -> Result<()> {
    if blank(line, PROFILE_BYTES) {
        return Ok(());
    }
    let profile = (line.len() <= PROFILE_BYTES)
        .then(|| serde_json::from_slice::<Value>(line).ok())
        .flatten()
        .unwrap_or_default();
    let root = &profile["root_event"];
    let (Some(session), Some(request), Some(process), Some(sequence)) = (
        profile["session_id"].as_str(),
        profile["request_id"].as_str(),
        root["process_id"].as_u64(),
        root["sequence_number"].as_str(),
    ) else {
        return unread(transaction, line, PROFILE_BYTES, start, end);
    };
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO profiles(session, request, process, sequence, start, end)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .sql()?
        .execute(params![
            session,
            request,
            index_db::key(process),
            sequence,
            start as i64,
            end as i64
        ])
        .sql()?;
    Ok(())
}
