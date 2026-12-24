//! The connections of a session and the segments of their logs, as the event
//! store names them. The request index and the event index each fold them with
//! `fold` into the same tables, so Traffic, the reads of one connection and the
//! completeness verdict count a loss by one rule.
use super::records::{
    Closed, FIRST_REQUEST, LOADER_KIND, MOST, Opened, PAGE_REFUSALS, Range, Recorder, Segment,
    payload,
};
use crate::{
    error::Result,
    event_window::unsigned,
    index_db::{self, SqlResult},
};
use rusqlite::{Connection as Database, OptionalExtension, Transaction, params};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Which connection: its session, the process that wrote its records and the
/// request ID they carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Key {
    pub(crate) session: u64,
    pub(crate) process: u64,
    pub(crate) request: u64,
}

/// A line that is no network record and may still be one `fold` reads. It
/// holds these bytes in the type it ends with.
pub(crate) const FAILURE_MARK: &[u8; 7] = b"failed\"";

fn clamp(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Folds one valid event of any category. A record that is none of a
/// connection's changes nothing, and one read twice counts once.
pub(crate) fn fold(transaction: &Transaction<'_>, event: &Value) -> Result<()> {
    let number = |name: &str| unsigned(&event[name]).unwrap_or(0);
    let kind = event["type"].as_str().unwrap_or("");
    let key = Key {
        session: number("session_id"),
        process: event["process_id"].as_u64().unwrap_or(0),
        request: number("request_id"),
    };
    if kind == "artifact_capture_failed" {
        return if key.request >= FIRST_REQUEST {
            failure(
                transaction,
                event,
                number("artifact_id"),
                number("sequence_number"),
            )
        } else {
            Ok(())
        };
    }
    if event["category"] != "network" {
        return Ok(());
    }
    let found = match kind {
        "request_started" if event["loader_kind"].as_i64() == Some(LOADER_KIND) => {
            return ensure(transaction, key);
        }
        "request_failed" => return page_refusal(transaction, event, key),
        "websocket_recorder" => {
            let bytes = payload(event).filter(|bytes| Recorder::decode(bytes).is_some());
            let Some(bytes) = bytes else { return Ok(()) };
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO socket_recorders(session, process, state, payload)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .sql()?
                .execute(params![
                    index_db::key(key.session),
                    index_db::key(key.process),
                    bytes[4],
                    bytes
                ])
                .sql()?;
            return Ok(());
        }
        "websocket_opened" | "websocket_messages" | "websocket_closed" => payload(event),
        _ => return Ok(()),
    };
    let Some(bytes) = found else { return Ok(()) };
    match kind {
        "websocket_opened" if Opened::decode(&bytes).is_some() => {
            ensure(transaction, key)?;
            transaction
                .prepare_cached(
                    "UPDATE sockets SET opened = ?4
                     WHERE session = ?1 AND process = ?2 AND request = ?3 AND opened IS NULL",
                )
                .sql()?
                .execute(params![
                    index_db::key(key.session),
                    index_db::key(key.process),
                    index_db::key(key.request),
                    bytes
                ])
                .sql()?;
        }
        "websocket_messages" => {
            if let Some(decoded) = Segment::decode(&bytes) {
                segment(transaction, key, &decoded, number("artifact_id"), &bytes)?;
            }
        }
        "websocket_closed" => {
            if let Some(closed) = Closed::decode(&bytes) {
                end(transaction, key, &closed, number("sequence_number"), &bytes)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether the event is a record only a connection has, which `fold` reads: it
/// says that its request is a WebSocket, whatever became of the request's start.
pub(crate) fn of_connection(event: &Value) -> bool {
    let is = |decodes: fn(&[u8]) -> bool| payload(event).is_some_and(|bytes| decodes(&bytes));
    match event["type"].as_str() {
        Some("websocket_opened") => is(|bytes| Opened::decode(bytes).is_some()),
        Some("websocket_messages") => is(|bytes| Segment::decode(bytes).is_some()),
        Some("websocket_closed") => is(|bytes| Closed::decode(bytes).is_some()),
        _ => false,
    }
}

fn ensure(transaction: &Transaction<'_>, key: Key) -> Result<()> {
    transaction
        .prepare_cached(
            "INSERT OR IGNORE INTO sockets(session, process, request) VALUES (?1, ?2, ?3)",
        )
        .sql()?
        .execute(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request)
        ])
        .sql()?;
    Ok(())
}

/// What a `request_failed` of the renderer says refused a WebSocket in the
/// page, before the browser was asked. Its scheme class tells it from a
/// request the same policy refused.
pub(crate) fn refused_in_page(event: &Value, text: &str) -> Option<&'static str> {
    if event["type"] != "request_failed"
        || event["initiator_process_id"].as_i64().unwrap_or(0) != 0
        || !matches!(event["scheme_class"].as_i64(), Some(3 | 4))
    {
        return None;
    }
    PAGE_REFUSALS.into_iter().find(|reason| *reason == text)
}

fn page_refusal(transaction: &Transaction<'_>, event: &Value, key: Key) -> Result<()> {
    let text = payload(event).and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(reason) = text.and_then(|text| refused_in_page(event, &text)) else {
        return Ok(());
    };
    ensure(transaction, key)?;
    transaction
        .prepare_cached(
            "UPDATE sockets SET refused = ?4 WHERE session = ?1 AND process = ?2 AND request = ?3",
        )
        .sql()?
        .execute(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request),
            reason
        ])
        .sql()?;
    Ok(())
}

fn segment(
    transaction: &Transaction<'_>,
    key: Key,
    segment: &Segment,
    artifact: u64,
    bytes: &[u8],
) -> Result<()> {
    let added = transaction
        .prepare_cached(
            "INSERT OR IGNORE INTO socket_segments(session, process, request, segment, artifact, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .sql()?
        .execute(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request),
            segment.index,
            index_db::key(artifact),
            bytes
        ])
        .sql()?;
    if added == 0 {
        return Ok(());
    }
    let failed = artifact != 0
        && transaction
            .prepare_cached("SELECT 1 FROM socket_failures WHERE artifact = ?1")
            .sql()?
            .exists([index_db::key(artifact)])
            .sql()?;
    ensure(transaction, key)?;
    let [sent, received] = &segment.ranges;
    transaction
        .prepare_cached(
            "UPDATE sockets SET records = records + 1, expected = max(expected, ?4),
                 unstored = unstored + ?5, payloads = max(COALESCE(payloads, 0), ?6),
                 sent = max(sent, ?7), sent_bytes = min(sent_bytes + ?8, ?11),
                 received = max(received, ?9), received_bytes = min(received_bytes + ?10, ?11)
             WHERE session = ?1 AND process = ?2 AND request = ?3",
        )
        .sql()?
        .execute(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request),
            i64::from(segment.index) + 1,
            artifact == 0 || failed,
            segment.payloads,
            clamp(sent.end()),
            clamp(sent.bytes),
            clamp(received.end()),
            clamp(received.bytes),
            clamp(MOST)
        ])
        .sql()?;
    Ok(())
}

fn end(
    transaction: &Transaction<'_>,
    key: Key,
    closed: &Closed,
    sequence: u64,
    bytes: &[u8],
) -> Result<()> {
    ensure(transaction, key)?;
    let lost = closed.totals[0].lost.saturating_add(closed.totals[1].lost);
    transaction
        .prepare_cached(
            "UPDATE sockets SET closed = ?4, closed_sequence = ?5, lost = ?6,
                 expected = max(expected, ?7), sent = max(sent, ?8),
                 sent_bytes = max(sent_bytes, ?9), received = max(received, ?10),
                 received_bytes = max(received_bytes, ?11)
             WHERE session = ?1 AND process = ?2 AND request = ?3 AND closed IS NULL",
        )
        .sql()?
        .execute(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request),
            bytes,
            index_db::key(sequence),
            clamp(lost),
            closed.segments,
            clamp(closed.totals[0].messages),
            clamp(closed.totals[0].bytes),
            clamp(closed.totals[1].messages),
            clamp(closed.totals[1].bytes)
        ])
        .sql()?;
    Ok(())
}

/// The transfer of a segment failed after its record had named it, or had no
/// answer when the capture ended. The mark is kept as it is and `unstored` counts
/// it, so that a reader looks; whether the segment is lost is for the list of
/// stored artifacts to say (`marked`).
fn failure(
    transaction: &Transaction<'_>,
    event: &Value,
    artifact: u64,
    sequence: u64,
) -> Result<()> {
    let reason = payload(event)
        .filter(|bytes| {
            (1..=64).contains(&bytes.len())
                && bytes
                    .iter()
                    .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        })
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| "unrecognized".into());
    let added = transaction
        .prepare_cached(
            "INSERT OR IGNORE INTO socket_failures(artifact, sequence, reason) VALUES (?1, ?2, ?3)",
        )
        .sql()?
        .execute(params![
            index_db::key(artifact),
            index_db::key(sequence),
            reason
        ])
        .sql()?;
    if added == 1 {
        transaction
            .prepare_cached(
                "UPDATE sockets SET unstored = unstored + 1 WHERE (session, process, request) IN
                     (SELECT session, process, request FROM socket_segments
                      WHERE artifact = ?1 AND artifact != 0)",
            )
            .sql()?
            .execute([index_db::key(artifact)])
            .sql()?;
    }
    Ok(())
}

/// A connection as its records describe it.
#[derive(Clone, Debug)]
pub(crate) struct Connection {
    pub(crate) key: Key,
    pub(crate) refused: Option<String>,
    pub(crate) opened: Option<Opened>,
    pub(crate) closed: Option<Closed>,
    closed_sequence: u64,
    /// Whether its log keeps what the messages held; None without a log.
    pub(crate) payloads: Option<bool>,
    pub(crate) records: u64,
    pub(crate) expected: u64,
    unstored: u64,
    /// Messages and bytes by direction, so far or at the end.
    pub(crate) messages: [u64; 2],
    pub(crate) bytes: [u64; 2],
}

impl Connection {
    /// Of a connection without compression, where a message is as long on the wire
    /// as in the log: whether the page sent one once the connection was gone. No
    /// wire had it, and the log does not say which one it was.
    pub(crate) fn sent_past_the_end(&self, direction: usize) -> bool {
        direction == 0 && self.closed.as_ref().is_some_and(|end| !end.wire_complete)
    }
}

const COLUMNS: &str = "session, process, request, refused, opened, closed, closed_sequence,
    payloads, records, expected, unstored, sent, sent_bytes, received, received_bytes";

fn connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<Connection> {
    let number = |at: usize| row.get::<_, i64>(at).map(|value| value as u64);
    Ok(Connection {
        key: Key {
            session: number(0)?,
            process: number(1)?,
            request: number(2)?,
        },
        refused: row.get(3)?,
        opened: row
            .get::<_, Option<Vec<u8>>>(4)?
            .and_then(|bytes| Opened::decode(&bytes)),
        closed: row
            .get::<_, Option<Vec<u8>>>(5)?
            .and_then(|bytes| Closed::decode(&bytes)),
        closed_sequence: number(6)?,
        payloads: row.get(7)?,
        records: number(8)?,
        expected: number(9)?,
        unstored: number(10)?,
        messages: [number(11)?, number(13)?],
        bytes: [number(12)?, number(14)?],
    })
}

/// The connection these records are of, if the index has one.
pub(crate) fn load(database: &Database, key: Key) -> Result<Option<Connection>> {
    database
        .prepare_cached(&format!(
            "SELECT {COLUMNS} FROM sockets WHERE session = ?1 AND process = ?2 AND request = ?3"
        ))
        .sql()?
        .query_row(
            params![
                index_db::key(key.session),
                index_db::key(key.process),
                index_db::key(key.request)
            ],
            connection,
        )
        .optional()
        .sql()
}

/// The connection whose log the artifact is a segment of.
pub(crate) fn owner(database: &Database, session: u64, artifact: u64) -> Result<Option<Key>> {
    database
        .prepare_cached(
            "SELECT process, request FROM socket_segments
             WHERE artifact = ?1 AND artifact != 0 AND session = ?2",
        )
        .sql()?
        .query_row(
            params![index_db::key(artifact), index_db::key(session)],
            |row| {
                Ok(Key {
                    session,
                    process: row.get::<_, i64>(0)? as u64,
                    request: row.get::<_, i64>(1)? as u64,
                })
            },
        )
        .optional()
        .sql()
}

/// The segments an `artifact_capture_failed` names, with its reason. It says what
/// the browser knew, which can be less than what became of the segment: whoever
/// counts or reads a log asks the list of stored artifacts for them and passes
/// those it holds on as `stored`.
pub(crate) fn marked(database: &Database) -> Result<HashMap<u64, String>> {
    database
        .prepare_cached(
            "SELECT f.artifact, f.reason FROM socket_failures f WHERE EXISTS
                 (SELECT 1 FROM socket_segments s WHERE s.artifact = f.artifact AND s.artifact != 0)",
        )
        .sql()?
        .query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))
        .sql()?
        .collect::<rusqlite::Result<_>>()
        .sql()
}

/// Why the bytes of a part of a log are not there. The names are those of
/// the records, or one of the reader's own.
pub(crate) const RECORD_MISSING: &str = "record_missing";

/// One segment of a log in its place, or the segments a missing record
/// leaves out.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    /// The first segment index it covers.
    pub(crate) index: u64,
    pub(crate) ranges: [Range; 2],
    /// Whether a message of the direction was still going on when it began.
    pub(crate) continues: [bool; 2],
    pub(crate) first_ns: Option<u64>,
    /// The artifact and digest of its bytes, unless `lost` says why not.
    pub(crate) artifact: u64,
    pub(crate) sha256: [u8; 32],
    /// The capture ended while it was being written.
    pub(crate) cut: bool,
    pub(crate) lost: Option<String>,
    /// The browser counted it as lost in its own `lost` already.
    known: bool,
}
impl Part {
    /// How many messages started before it, which is where its first one stands
    /// among the messages of both directions.
    pub(crate) fn position(&self) -> u64 {
        self.ranges[0].first.saturating_add(self.ranges[1].first)
    }
    pub(crate) fn started(&self) -> u64 {
        self.ranges[0]
            .started
            .saturating_add(self.ranges[1].started)
    }
    /// The position after its last message.
    pub(crate) fn end(&self) -> u64 {
        self.position().saturating_add(self.started())
    }
    /// Whether a message of the direction was still going on when it ended.
    pub(crate) fn goes_on(&self, direction: usize) -> bool {
        let range = &self.ranges[direction];
        u64::from(self.continues[direction]).saturating_add(range.started) > range.finished
    }
}

/// The log of a connection in order, with a part for every segment whose
/// record is missing. A failure mark says why a segment is lost, unless it is one
/// of `stored`.
pub(crate) fn parts(
    database: &Database,
    connection: &Connection,
    stored: &HashSet<u64>,
) -> Result<Vec<Part>> {
    let key = connection.key;
    let mut statement = database
        .prepare_cached(
            "SELECT s.artifact, s.payload, f.sequence, f.reason FROM socket_segments s
             LEFT JOIN socket_failures f ON f.artifact = s.artifact AND s.artifact != 0
             WHERE s.session = ?1 AND s.process = ?2 AND s.request = ?3 ORDER BY s.segment",
        )
        .sql()?;
    let mut rows = statement
        .query(params![
            index_db::key(key.session),
            index_db::key(key.process),
            index_db::key(key.request)
        ])
        .sql()?;
    let mut parts: Vec<Part> = Vec::new();
    // Where the log stands: the next index, how many messages of each
    // direction started, and whether the last of them is still going on.
    let (mut next, mut reached, mut open) = (0u64, [0u64; 2], [false; 2]);
    while let Some(row) = rows.next().sql()? {
        let bytes: Vec<u8> = row.get(1).sql()?;
        let Some(segment) = Segment::decode(&bytes) else {
            return Err(index_db::distrust(database));
        };
        let index = u64::from(segment.index);
        // The numbers go up from part to part and leave none out, whatever the
        // records say: one that begins before the last ended names its messages
        // twice, and they count once.
        let first = [0, 1].map(|d| segment.ranges[d].first.max(reached[d]));
        if index > next || first != reached {
            parts.push(missing(next, reached, open, first));
            open = segment.ranges.map(|r| r.finished > r.started);
        }
        let ranges = [0, 1].map(|d| Range {
            first: first[d],
            started: segment.ranges[d].end().saturating_sub(first[d]),
            ..segment.ranges[d]
        });
        let failure = row
            .get::<_, Option<i64>>(2)
            .sql()?
            .map(|sequence| sequence as u64);
        let refused = segment.refusal().map(str::to_owned);
        let known = refused.is_some()
            || failure.is_some_and(|sequence| sequence < connection.closed_sequence);
        let artifact = row.get::<_, i64>(0).sql()? as u64;
        let mark: Option<String> = row.get(3).sql()?;
        let part = Part {
            index,
            ranges,
            continues: open,
            first_ns: Some(segment.first_ns),
            artifact,
            sha256: segment.sha256,
            cut: segment.state == 2,
            lost: refused.or(mark.filter(|_| !stored.contains(&artifact))),
            known,
        };
        open = [0, 1].map(|d| part.goes_on(d));
        reached = ranges.map(|range| range.end());
        parts.push(part);
        next = index + 1;
    }
    if let Some(closed) = &connection.closed
        && u64::from(closed.segments) > next
    {
        let ends = [0, 1].map(|d| closed.totals[d].messages.max(reached[d]));
        parts.push(missing(next, reached, open, ends));
    }
    Ok(parts)
}

fn missing(index: u64, reached: [u64; 2], open: [bool; 2], next: [u64; 2]) -> Part {
    Part {
        index,
        ranges: [0, 1].map(|d| Range {
            first: reached[d],
            started: next[d].saturating_sub(reached[d]),
            finished: 0,
            bytes: 0,
        }),
        continues: open,
        first_ns: None,
        artifact: 0,
        sha256: [0; 32],
        cut: false,
        lost: Some(RECORD_MISSING.into()),
        known: false,
    }
}

/// Messages of each direction of which no byte or not every byte is stored,
/// each counted once however many parts it runs through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loss {
    pub(crate) messages: [u64; 2],
    pub(crate) segments: u64,
}
impl Loss {
    pub(crate) fn total(&self) -> u64 {
        self.messages[0].saturating_add(self.messages[1])
    }
}

fn touched(parts: &[Part], lost: impl Fn(&Part) -> bool) -> [u64; 2] {
    [0, 1].map(|direction| {
        let (mut count, mut through) = (0u64, 0u64);
        for part in parts.iter().filter(|part| lost(part)) {
            let range = &part.ranges[direction];
            let from = range
                .first
                .saturating_sub(u64::from(part.continues[direction]))
                .max(through);
            count = count.saturating_add(range.end().saturating_sub(from));
            through = through.max(range.end());
        }
        count
    })
}

/// What a connection lost: what the browser counted when it wrote the end, and
/// what it could not know then: a segment the receiver refused later, a record
/// that is missing, and an artifact `absent` says no store holds. A segment that
/// is one of `stored` is none of it, whatever the browser thought.
pub(crate) fn loss(
    database: &Database,
    connection: &Connection,
    absent: &HashSet<u64>,
    stored: &HashSet<u64>,
) -> Result<Loss> {
    let counted = connection
        .closed
        .as_ref()
        .map_or([0; 2], |closed| closed.totals.map(|total| total.lost));
    if connection.unstored == 0 && connection.records == connection.expected && absent.is_empty() {
        return Ok(Loss {
            messages: counted,
            segments: 0,
        });
    }
    let parts = parts(database, connection, stored)?;
    Ok(loss_of(connection, &parts, |part| {
        absent.contains(&part.artifact)
    }))
}

/// `loss` over parts already read; `gone` is what the reader itself found
/// missing.
pub(crate) fn loss_of(
    connection: &Connection,
    parts: &[Part],
    gone: impl Fn(&Part) -> bool,
) -> Loss {
    let lost = |part: &Part| part.lost.is_some() || (part.artifact != 0 && gone(part));
    // Counted by the browser, which leaves it to say what else it counted: what
    // was cut from a segment that is stored.
    let known = touched(parts, |part| part.known);
    let all = touched(parts, lost);
    let counted = connection
        .closed
        .as_ref()
        .map_or([0; 2], |closed| closed.totals.map(|total| total.lost));
    let listed = parts.iter().filter(|part| lost(part)).count() as u64;
    // One part stands for every segment a missing record leaves out.
    let unlisted = connection.expected.saturating_sub(connection.records);
    let holes = parts
        .iter()
        .filter(|part| part.lost.as_deref() == Some(RECORD_MISSING))
        .count() as u64;
    Loss {
        messages: [0, 1].map(|d| {
            counted[d]
                .saturating_sub(known[d])
                .saturating_add(all[d])
                .min(connection.messages[d])
        }),
        segments: listed - holes + unlisted,
    }
}

/// Whether anything looked for connections: the newest of each kind of record
/// the browser wrote about its own recorder.
pub(crate) fn recorder(database: &Database) -> Result<Option<Recorder>> {
    let mut statement = database
        .prepare_cached("SELECT payload FROM socket_recorders ORDER BY state")
        .sql()?;
    let records = statement
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    Ok(records
        .iter()
        .filter_map(|bytes| Recorder::decode(bytes))
        .reduce(|held, new| Recorder {
            ended: held.ended || new.ended,
            payloads: held.payloads || new.payloads,
            logs: held.logs || new.logs,
            others: held.others || new.others,
        }))
}

/// Every connection of the session, counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) recorder: Option<Recorder>,
    pub(crate) connections: u64,
    pub(crate) opened: u64,
    pub(crate) refused_in_page: u64,
    /// Neither an end nor a refusal is recorded, or the capture ended first.
    pub(crate) open: u64,
    pub(crate) messages: [u64; 2],
    pub(crate) segments: u64,
    pub(crate) loss: Loss,
}

/// `stored` holds the marked segments that are not to count as lost.
pub(crate) fn facts(database: &Database, stored: &HashSet<u64>) -> Result<Facts> {
    // sum() fails when it does not fit and total() cannot. It is exact up to MOST.
    let sum = |column: &str| format!("CAST(min(total({column}), {MOST}.0) AS INTEGER)");
    let mut facts = database
        .query_row(
            &format!(
                "SELECT count(*), COALESCE(sum(opened IS NOT NULL), 0), COALESCE(sum(refused IS NOT NULL), 0),
                     COALESCE(sum(closed IS NULL AND refused IS NULL OR substr(closed, 5, 1) = x'06'), 0),
                     {}, {}, {}
                 FROM sockets",
                sum("sent"),
                sum("received"),
                sum("expected")
            ),
            [],
            |row| {
                let number = |at: usize| row.get::<_, i64>(at).map(|value| value as u64);
                Ok(Facts {
                    recorder: None,
                    connections: number(0)?,
                    opened: number(1)?,
                    refused_in_page: number(2)?,
                    open: number(3)?,
                    messages: [number(4)?, number(5)?],
                    segments: number(6)?,
                    loss: Loss::default(),
                })
            },
        )
        .sql()?;
    facts.recorder = recorder(database)?;
    facts.loss = session_loss(database, &HashSet::new(), stored)?;
    Ok(facts)
}

/// What every connection of the session lost, with the segments whose artifact
/// is in `absent` counted as lost too, and none that is in `stored`.
pub(crate) fn session_loss(
    database: &Database,
    absent: &HashSet<u64>,
    stored: &HashSet<u64>,
) -> Result<Loss> {
    let mut total = Loss::default();
    let mut add = |loss: Loss| {
        for direction in 0..2 {
            total.messages[direction] =
                total.messages[direction].saturating_add(loss.messages[direction]);
        }
        total.segments = total.segments.saturating_add(loss.segments);
    };
    let mut wanted = BTreeSet::new();
    let mut statement = database
        .prepare_cached("SELECT session, process, request FROM socket_segments WHERE artifact = ?1")
        .sql()?;
    let key = |row: &rusqlite::Row<'_>| {
        Ok(Key {
            session: row.get::<_, i64>(0)? as u64,
            process: row.get::<_, i64>(1)? as u64,
            request: row.get::<_, i64>(2)? as u64,
        })
    };
    for artifact in absent {
        let found = statement
            .query_row([index_db::key(*artifact)], key)
            .optional()
            .sql()?;
        wanted.extend(found);
    }
    let mut statement = database
        .prepare_cached(&format!(
            "SELECT {COLUMNS} FROM sockets WHERE lost != 0 OR unstored != 0 OR records != expected"
        ))
        .sql()?;
    let mut affected = statement
        .query_map([], connection)
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    for held in &affected {
        wanted.remove(&held.key);
    }
    for key in wanted {
        affected.extend(load(database, key)?);
    }
    for held in &affected {
        add(loss(database, held, absent, stored)?);
    }
    Ok(total)
}
