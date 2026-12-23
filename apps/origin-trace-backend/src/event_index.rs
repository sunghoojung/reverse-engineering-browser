//! Identity indexes of the event store and the origin trace edge store
//! (`index_db`), so Origin Trace walks back through a session of any length
//! by identity instead of loading its newest records. The event index maps
//! `(session, process, sequence)` and request IDs to record byte ranges and
//! keeps each stream's queue-drop markers; the edge index maps an edge's
//! source event to its record. Records are read back from the stores, so the
//! indexes hold identifiers and offsets only. The event index also keeps the
//! whole store's gap totals (sequence gaps per stream, queue drops, named
//! capture-limit gaps and unreadable lines) with the rules of the polling
//! window, so `/api/events` counts every record instead of its newest bytes,
//! and the session summary's counts (`session_summary::Fold`), so a summary
//! covers the whole store by reading a few rows.
//!
//! A line that is no record hides only itself. Its byte range is kept
//! (`index_db::unreadable`), every other record is read, and a trace, a profile
//! lookup and the session summary name the lines they could not read. A trace
//! still refuses a store with two records of one identity, since it could not
//! say which of them it followed.
//!
//! A third index maps each request root of the signal store to its newest
//! request signal profile, so Traffic's Signals finds a profile of any age.
use crate::{
    error::{Code, Error, Result},
    event_query::StoredNames,
    index_db::{self, Indexed, Position, SqlResult, Unreadable, unreadable},
    origin_trace::{self, Reference},
    session_completeness::files::Stores,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::{
    fs::File,
    path::Path,
    time::{Duration, Instant},
};

mod ends;
mod fold;
pub(crate) mod refused_executions;
mod schema;
mod stored;
mod totals;

#[cfg(test)]
pub use ends::UnreportedStream;
pub use ends::{Ends, Problem, ReportedStream, Span, ends};
use fold::{EventFold, fold_edge, fold_profile};
pub use refused_executions::{RefusedExecutions, told as refused_executions_told};
pub(crate) use schema::EVENT_SCHEMA;
use schema::{EDGE_SCHEMA, EDGES_FORMAT, EVENTS_FORMAT, PROFILE_SCHEMA, PROFILES_FORMAT};
pub use totals::{Totals, totals};

pub const EVENTS_SUFFIX: &str = ".events-v1";
pub const EDGES_SUFFIX: &str = ".edges-v1";
pub const PROFILES_SUFFIX: &str = ".profiles-v1";
/// The largest event or edge record a trace reads.
pub const RECORD_BYTES: usize = 4096;
/// The largest request signal profile record: 8 KiB of profile with room
/// for the broker's encoding.
const PROFILE_BYTES: usize = 16384;
/// Bytes folded per call, so a reader never waits on the index for long.
const FOLD_BYTES: u64 = 64 * 1024 * 1024;
/// How long a trace read may spend bringing its indexes up to the stores.
pub const TRACE_DEADLINE: Duration = Duration::from_secs(5);

/// The exact request root a signal profile is selected by.
pub struct ProfileKey<'a> {
    pub session: &'a str,
    pub request: &'a str,
    pub process: u64,
    pub sequence: &'a str,
}

/// What one event record is to a trace.
enum Event {
    Record(Reference, Value),
    /// A gap marker, which shares the last event's identity: a queue-drop
    /// marker of its stream when `drop` names one, else a named capture-limit
    /// gap, which no trace reads.
    Gap {
        reference: Reference,
        event: Value,
        /// A marker the trace cannot read is damage to the trace, yet still
        /// a gap record to the totals, as it is to the polling window.
        drop: Result<Option<(String, u32)>>,
    },
}

/// Reads one event line as the trace reads it. Gap markers share the last
/// event's identity and never stand for it: a queue-drop marker counts for
/// its stream, and a named capture-limit gap is a sampling limit, not a loss.
fn event(line: &[u8]) -> Result<Event> {
    if line.len() > RECORD_BYTES {
        return Err(Error::new(
            500,
            "The evidence store contains an oversized event",
        ));
    }
    let event: Value = serde_json::from_slice(line)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| Error::new(500, "The evidence store contains a malformed event"))?;
    let reference = origin_trace::reference(&event)?;
    if event["type"] != "gap" {
        return Ok(Event::Record(reference, event));
    }
    let drop = origin_trace::drop_marker(&event)
        .map(|marker| marker.map(|(session, process, _)| (session, process)));
    Ok(Event::Gap {
        reference,
        event,
        drop,
    })
}

/// Reads one edge line, validated, by its source.
fn edge(line: &[u8]) -> Result<(Reference, Value)> {
    if line.len() > RECORD_BYTES {
        return Err(Error::new(
            500,
            "The evidence store contains an oversized origin trace edge",
        ));
    }
    let edge: Value = serde_json::from_slice(line)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| {
            Error::new(
                500,
                "The evidence store contains a malformed origin trace edge",
            )
        })?;
    Ok((origin_trace::validate_edge(&edge)?, edge))
}

fn number(value: &str) -> i64 {
    index_db::key(value.parse().unwrap_or(0))
}

fn duplicate_event() -> Error {
    Error::bad("Origin trace input contains a duplicate event reference")
}

/// One store and its identity index.
struct StoreIndex {
    index: Indexed,
    fold: Box<dyn index_db::Fold + Send>,
    /// The longest unterminated tail that can still become a record.
    max_line: usize,
}

impl StoreIndex {
    /// Folds appended records until caught up or past `deadline`, which the
    /// time to open the index does not count against. Returns the store and
    /// where the index stands, or None when there is no store. A damaged index
    /// is built again, so what it still held is read from byte 0.
    fn refresh(&mut self, deadline: Instant) -> Result<Option<(File, Position)>> {
        index_db::again(|| self.fold_until(deadline))
    }

    fn fold_until(&mut self, deadline: Instant) -> Result<Option<(File, Position)>> {
        let Some((mut file, mut position, deadline)) = self.index.open_by(deadline)? else {
            return Ok(None);
        };
        while !position.caught_up(0) && Instant::now() < deadline {
            let before = position.indexed_to;
            position = self.index.sidecar().fold(
                &mut file,
                &position,
                FOLD_BYTES,
                deadline,
                self.max_line,
                self.fold.as_mut(),
            )?;
            // A long line is read on over several folds, each of which moves
            // `scanned_to` alone.
            if position.indexed_to == before && !position.long_line {
                break;
            }
        }
        Ok(Some((file, position)))
    }

    /// The lines of the store the index left out for any of `kinds`.
    fn unreadable(&mut self, position: &Position, kinds: i64) -> Result<Unreadable> {
        Unreadable::read(self.index.sidecar().connection(), position, kinds)
    }

    fn records(
        &mut self,
        file: &mut File,
        sql: &str,
        parameters: impl rusqlite::Params,
    ) -> Result<Vec<Value>> {
        let connection = self.index.sidecar().connection();
        let ranges: Vec<(i64, i64)> = connection
            .prepare_cached(sql)
            .sql()?
            .query_map(parameters, |row| Ok((row.get(0)?, row.get(1)?)))
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        ranges
            .into_iter()
            .map(|(start, end)| {
                index_db::record(connection, file, start, end, |line| {
                    serde_json::from_slice(line).ok()
                })
            })
            .collect()
    }
}

fn indexing(position: &Position) -> Error {
    Error::new(
        503,
        format!(
            "Origin Trace is still indexing the evidence stores ({} of {} MiB). Try again shortly.",
            position.indexed_to >> 20,
            position.file_end.div_ceil(1 << 20)
        ),
    )
    .with_code(Code::IndexUnavailable)
}

/// The unterminated last line of a store, when it is a whole record. A writer
/// appends the newline last, so a line that parses as one object is complete;
/// anything shorter is a write in progress and is not read yet.
fn tail(file: &mut File, position: &Position) -> Result<Option<Vec<u8>>> {
    if position.indexed_to >= position.file_end
        || position.long_line
        || !position.caught_up(RECORD_BYTES as u64)
    {
        return Ok(None);
    }
    let bytes = index_db::read_range(file, position.indexed_to, position.file_end)?;
    if bytes.contains(&b'\n') {
        return Err(indexing(position));
    }
    let complete = serde_json::from_slice::<Value>(&bytes).is_ok_and(|value| value.is_object());
    Ok(complete.then_some(bytes))
}

/// How long a record lookup folds appended records before it answers from
/// where the index stands; the background indexer keeps it within a second
/// of the store.
pub const LOCATE_DEADLINE: Duration = Duration::from_secs(1);

/// Where one record sits: its byte range when the indexed prefix holds it,
/// and how far that prefix reaches. Absent from a caught-up index is absent
/// from the store, but for an unterminated record still being written and the
/// lines that could not be read.
pub struct Located {
    pub range: Option<(u64, u64)>,
    pub unreadable: u64,
    pub indexed_to: u64,
    pub store_end: u64,
    pub caught_up: bool,
}

/// The event index as the session summary reads it.
pub struct SummaryIndex<'a> {
    pub position: Position,
    /// Why the index cannot read past `position`, when it cannot.
    pub stopped: Option<Error>,
    pub connection: &'a Connection,
}

/// One session's flow graph records as the event index holds them.
pub struct FlowRows {
    /// Where the index stands; every row starts below `indexed_to`.
    pub position: Position,
    /// Byte ranges `[start, end)` of the records, the newline included.
    pub rows: Vec<(u64, u64)>,
    /// The lines no row stands for, as a sentence.
    pub damage: Option<String>,
}

/// The event and edge indexes of one session's stores.
pub struct Indexes {
    events: StoreIndex,
    edges: StoreIndex,
    profiles: StoreIndex,
}

impl Indexes {
    /// The files these index, with the artifact store beside them.
    pub fn stores<'a>(&'a self, artifacts: &'a Path) -> Stores<'a> {
        Stores {
            events: self.events.index.source(),
            trace: self.edges.index.source(),
            signals: self.profiles.index.source(),
            artifacts,
        }
    }

    pub fn new(store: &Path, trace_store: &Path, signal_store: &Path) -> Self {
        Self {
            events: StoreIndex {
                index: Indexed::new(store, EVENTS_SUFFIX, EVENTS_FORMAT, EVENT_SCHEMA),
                fold: Box::<EventFold>::default(),
                max_line: RECORD_BYTES,
            },
            edges: StoreIndex {
                index: Indexed::new(trace_store, EDGES_SUFFIX, EDGES_FORMAT, EDGE_SCHEMA),
                fold: Box::new(fold_edge),
                max_line: RECORD_BYTES,
            },
            profiles: StoreIndex {
                index: Indexed::new(
                    signal_store,
                    PROFILES_SUFFIX,
                    PROFILES_FORMAT,
                    PROFILE_SCHEMA,
                ),
                fold: Box::new(fold_profile),
                max_line: PROFILE_BYTES,
            },
        }
    }

    /// Folds appended records into every index until `deadline`. One store's
    /// failure does not stop the others from catching up.
    pub fn catch_up(&mut self, deadline: Instant) -> Result<()> {
        let events = self.events.refresh(deadline);
        let edges = self.edges.refresh(deadline);
        let profiles = self.profiles.refresh(deadline);
        events.and(edges).and(profiles).map(|_| ())
    }

    /// The newest request signal profile of one request root, from a signal
    /// store of any length; None when no profile has that root, and an error
    /// that names them when lines that could be it cannot be read. A
    /// root the index has not reached yet past `deadline` is refused with how
    /// far it got, since its profile may sit in the unindexed bytes. So is
    /// one of a session whose signal store is not there: nothing says then
    /// that the request had no profile.
    pub fn signal_profile(&mut self, key: &ProfileKey, deadline: Instant) -> Result<Option<Value>> {
        let Some((mut file, position)) = self.profiles.refresh(deadline)? else {
            if !self.events.index.source().exists() {
                return Ok(None);
            }
            return Err(Error::new(
                500,
                format!(
                    "The store of request signal profiles ({}) is not in this session, so whether this request has a profile is not known. If another copy of the session has it, restore it from there.",
                    self.profiles.index.source_name()
                ),
            )
            .with_code(Code::EvidenceUnavailable));
        };
        let range: Option<(i64, i64)> = self
            .profiles
            .index
            .sidecar()
            .connection()
            .prepare_cached(
                "SELECT start, end FROM profiles
                 WHERE session = ?1 AND request = ?2 AND process = ?3 AND sequence = ?4",
            )
            .sql()?
            .query_row(
                params![
                    key.session,
                    key.request,
                    index_db::key(key.process),
                    key.sequence
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .sql()?;
        let Some((start, end)) = range else {
            if !position.caught_up(PROFILE_BYTES as u64) {
                return Err(Error::new(
                    503,
                    format!(
                        "The request signal profiles are still being indexed ({} of {} MiB). Try again shortly.",
                        position.indexed_to >> 20,
                        position.file_end.div_ceil(1 << 20)
                    ),
                )
                .with_code(Code::IndexUnavailable));
            }
            // A line that could not be read may be the profile asked for.
            let unread = self.profiles.unreadable(&position, unreadable::LINE)?;
            return match unread.sentence("the request signal profiles") {
                None => Ok(None),
                Some(lines) => Err(Error::new(
                    404,
                    format!(
                        "No request signal profile matches the selected request. {lines}. The profile may be one of them."
                    ),
                )),
            };
        };
        let connection = self.profiles.index.sidecar().connection();
        index_db::record(connection, &mut file, start, end, |line| {
            serde_json::from_slice(line).ok()
        })
        .map(Some)
    }

    /// The event store's gap totals once its index has caught up, folding
    /// until `deadline`. None while the index is behind, so a caller reports
    /// the window's counts rather than a part of the store as all of it, and
    /// when there is no store.
    pub fn event_totals(&mut self, deadline: Instant) -> Result<Option<Totals>> {
        let Some((_, position)) = self.events.refresh(deadline)? else {
            return Ok(None);
        };
        if !position.caught_up(RECORD_BYTES as u64) {
            return Ok(None);
        }
        totals(self.events.index.sidecar().connection(), &position).map(Some)
    }

    /// Every category and type the store holds a record of, folding until
    /// `deadline`.
    pub fn event_names(&mut self, deadline: Instant) -> Result<StoredNames> {
        let Some((_, position)) = self.events.refresh(deadline)? else {
            return Ok(StoredNames::default());
        };
        let behind = (!position.caught_up(RECORD_BYTES as u64)).then(|| indexing(&position));
        let names = self
            .events
            .index
            .sidecar()
            .connection()
            .prepare_cached("SELECT category, type FROM summary_types")
            .sql()?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        Ok(StoredNames { names, behind })
    }

    /// Where the record `(session, process, sequence)` sits in an event store
    /// of any length, folding until `deadline`; None when there is no store.
    /// With no session, each session with a stream of `process` is looked up.
    /// An index that cannot be brought up to the store answers from where it
    /// stands, and says so.
    pub fn locate(
        &mut self,
        session: Option<u64>,
        process: u32,
        sequence: u64,
        deadline: Instant,
    ) -> Result<Option<Located>> {
        let (position, stopped) = match self.events.refresh(deadline) {
            Ok(None) => return Ok(None),
            Ok(Some((_, position))) => (position, false),
            Err(_) => match self.events.index.open()? {
                Some((_, position)) => (position, true),
                None => return Ok(None),
            },
        };
        let connection = self.events.index.sidecar().connection();
        let sessions: Vec<i64> = match session {
            Some(session) => vec![index_db::key(session)],
            None => connection
                .prepare_cached("SELECT session FROM streams WHERE process = ?1")
                .sql()?
                .query_map([i64::from(process)], |row| row.get(0))
                .sql()?
                .collect::<rusqlite::Result<_>>()
                .sql()?,
        };
        let mut range = None;
        for session in sessions {
            range = connection
                .prepare_cached(
                    "SELECT start, end FROM events WHERE session = ?1 AND process = ?2 AND sequence = ?3",
                )
                .sql()?
                .query_row(
                    params![session, i64::from(process), index_db::key(sequence)],
                    |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
                )
                .optional()
                .sql()?;
            if range.is_some() {
                break;
            }
        }
        Ok(Some(Located {
            range,
            unreadable: Unreadable::read(connection, &position, unreadable::LINE)?.lines,
            indexed_to: position.indexed_to,
            store_end: position.file_end,
            caught_up: !stopped && position.caught_up(RECORD_BYTES as u64),
        }))
    }

    /// The event index brought up to the store until `deadline`, for the
    /// session summary and the debugger threads, and where it stands; None
    /// when there is no store.
    /// Its counts and gap totals describe the same indexed prefix. An index
    /// that cannot be brought up to the store stands where it is, with that
    /// error beside it.
    pub fn summary_index(&mut self, deadline: Instant) -> Result<Option<SummaryIndex<'_>>> {
        let (position, stopped) = match self.events.refresh(deadline) {
            Ok(None) => return Ok(None),
            Ok(Some((_, position))) => (position, None),
            Err(error) => match self.events.index.open()? {
                Some((_, position)) => (position, Some(error)),
                None => return Ok(None),
            },
        };
        Ok(Some(SummaryIndex {
            position,
            stopped,
            connection: self.events.index.sidecar().connection(),
        }))
    }

    /// The flow graph's records of `session` that start at or after `from`,
    /// at most `limit` of them in store order, from the event index brought
    /// up to the store until `deadline`; None when there is no store.
    pub fn flow_rows(
        &mut self,
        session: u64,
        from: u64,
        limit: usize,
        deadline: Instant,
    ) -> Result<Option<FlowRows>> {
        let Some((_, position)) = self.events.refresh(deadline)? else {
            return Ok(None);
        };
        let kinds = unreadable::LINE | unreadable::DUPLICATE;
        let lines = self.events.unreadable(&position, kinds)?;
        let damage = lines.sentence("the event store");
        // `kind = 2` lets SQLite use the partial index, which a bound
        // parameter alone never implies.
        let rows = self
            .events
            .index
            .sidecar()
            .connection()
            .prepare_cached(
                "SELECT start, end FROM events WHERE session = ?1 AND kind = 2 AND start >= ?2
                 ORDER BY start LIMIT ?3",
            )
            .sql()?
            .query_map(
                params![
                    index_db::key(session),
                    from as i64,
                    i64::try_from(limit).unwrap_or(i64::MAX)
                ],
                |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
            )
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        Ok(Some(FlowRows {
            position,
            rows,
            damage,
        }))
    }

    /// Removes every index, before a capture clear empties their stores.
    pub fn discard(&mut self) -> Result<()> {
        self.events.index.discard()?;
        self.edges.index.discard()?;
        self.profiles.index.discard()
    }
}

#[cfg(test)]
mod tests;
