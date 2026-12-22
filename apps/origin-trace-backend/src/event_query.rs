//! Filtered, cursor-paged reads of append-only JSONL evidence.
//!
//! The polling window in `event_window` answers "what is newest" for the UI.
//! These reads answer an agent's narrower question, such as "the Wasm samples
//! of one frame", without moving the whole tail. There is no cache: each
//! request reads at most one scan budget of complete, newline-terminated
//! records from an explicit byte cursor. A record still being written is not
//! returned until its newline arrives, so a cursor never splits a record.
//! Stored records are not rewritten; a filter only selects them. Responses add
//! `wasm_observation` beside the hex payload of native Wasm dispatch and
//! call_indirect events, and `wasm_overflow` beside an overflow identity.
//! That decode reads the payload only.
use crate::{
    app::{Query, validate_event},
    error::{Code, Error, Result},
    event_window::{self, NamedGap},
    evidence,
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

mod detail;
mod page;

pub use detail::{read_newest_record, read_request_range, read_request_records, visit_records_at};
use page::last_boundary;
pub use page::{Page, read_page};

pub const SCAN_BYTES: u64 = event_window::SCAN_BYTES as u64;
pub const EVENT_RECORD_BYTES: usize = 4096;
const MAX_LIST: usize = 16;
const MAX_NAME: usize = 64;

/// Identity fields an event filter can match exactly. Values are compared as
/// unsigned integers, whether the record stores a decimal string or a number.
pub const EVENT_ID_FIELDS: [&str; 9] = [
    "session_id",
    "navigation_id",
    "frame_id",
    "tab_id",
    "process_id",
    "artifact_id",
    "request_id",
    "parent_event_id",
    "sequence_number",
];

/// Where a page starts. Offsets are record boundaries in the store this
/// backend reads; they are not portable between stores or after a clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    /// Newest complete records, reading backward from the last newline.
    Tail,
    /// Oldest records that start at or after this boundary, reading forward.
    After(u64),
    /// Newest records that end at or before this boundary, reading backward.
    Before(u64),
}

/// The bytes that hold one indexed request's records
/// (`RequestIndex::member_range`). `indexed` is false while the index has not
/// reached the end of the store, when later records may lie past `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordRange {
    pub first: u64,
    pub end: u64,
    pub indexed: bool,
}

/// What a per-request detail read covered. A record outside it is unknown,
/// not absent, so a route reports this beside any empty answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coverage {
    scope: &'static str,
    complete: bool,
    scan_start: u64,
    scan_end: u64,
    store_end: u64,
    limited: bool,
    budget_exhausted: bool,
    malformed_lines: u64,
    unterminated_tail_bytes: u64,
}
impl Coverage {
    /// A read of every record the request index located, which is the whole
    /// store once the index has folded it to `store_end`.
    pub fn located(indexed_to: u64, store_end: u64, caught_up: bool, malformed: u64) -> Self {
        Self {
            scope: if caught_up { "store" } else { "bounded_range" },
            complete: caught_up && malformed == 0,
            scan_start: 0,
            scan_end: indexed_to,
            store_end,
            limited: false,
            budget_exhausted: false,
            malformed_lines: malformed,
            unterminated_tail_bytes: 0,
        }
    }
    /// Absence in the answer is a fact: the read covered its whole scope, or
    /// stopped because it found the one newest record it was asked for.
    pub fn complete(&self) -> bool {
        self.complete
    }
    /// The record boundary the read stopped at: a forward read resumes here.
    pub fn scan_end(&self) -> u64 {
        self.scan_end
    }
    pub fn to_json(self) -> Value {
        json!({
            "scope": self.scope,
            "complete": self.complete,
            "scan_start": self.scan_start.to_string(),
            "scan_end": self.scan_end.to_string(),
            "store_end": self.store_end.to_string(),
            "limited": self.limited,
            "budget_exhausted": self.budget_exhausted,
            "malformed_lines": self.malformed_lines,
            "unterminated_tail_bytes": self.unterminated_tail_bytes.to_string(),
        })
    }
}

/// Gap accounting with the same rules as the polling window, applied to the
/// records a filtered read actually scanned.
#[derive(Default)]
pub struct Tally {
    streams: HashMap<(u64, u64), (u64, u64, HashSet<u64>)>,
    queue_drops: u64,
    queue_drops_saturated: bool,
    named_gaps: Vec<NamedGap>,
    named_positions: HashMap<(String, String), usize>,
    broker_refusals: Vec<crate::broker_refusal::RefusalCount>,
    malformed_lines: u64,
}
impl Tally {
    pub fn record(&mut self, event: &Value) -> Result<()> {
        let session =
            event_window::unsigned(&event["session_id"]).ok_or_else(event_window::malformed)?;
        let process =
            event_window::unsigned(&event["process_id"]).ok_or_else(event_window::malformed)?;
        let sequence = event_window::unsigned(&event["sequence_number"])
            .ok_or_else(event_window::malformed)?;
        let stream = self
            .streams
            .entry((session, process))
            .or_insert_with(|| (sequence, sequence, HashSet::new()));
        stream.0 = stream.0.min(sequence);
        stream.1 = stream.1.max(sequence);
        stream.2.insert(sequence);
        if let Some((category, reason)) = crate::broker_refusal::reason(event) {
            crate::broker_refusal::count(&mut self.broker_refusals, category, reason, 1);
        }
        if event["type"] != "gap" {
            return Ok(());
        }
        event_window::add(
            &mut self.queue_drops,
            &mut self.queue_drops_saturated,
            event_window::dropped_records(event),
        );
        if let Some(named) = event_window::named_gap(event) {
            match self.named_positions.get(named.as_ref()) {
                Some(&position) => self.named_gaps[position].count += 1,
                None => {
                    let (category, reason) = *named;
                    self.named_positions
                        .insert((category.clone(), reason.clone()), self.named_gaps.len());
                    self.named_gaps.push(NamedGap {
                        category,
                        reason,
                        count: 1,
                    });
                }
            }
        }
        Ok(())
    }
    /// Lines this read skipped because they were not valid events.
    pub fn malformed_lines(&self) -> u64 {
        self.malformed_lines
    }
    #[cfg(test)]
    pub fn named_gaps(&self) -> &[NamedGap] {
        &self.named_gaps
    }
    #[cfg(test)]
    pub fn queue_drops(&self) -> (u64, bool) {
        (self.queue_drops, self.queue_drops_saturated)
    }
    /// Absent sequence IDs inside each stream's observed bounds.
    pub fn sequence_gaps(&self) -> (u64, bool) {
        let mut total = 0;
        let mut saturated = false;
        for (low, high, seen) in self.streams.values() {
            event_window::add(
                &mut total,
                &mut saturated,
                high - low - (seen.len() as u64 - 1),
            );
        }
        (total, saturated)
    }
    /// The gap fields of the `Events` document.
    pub fn write(&self, document: &mut Value) {
        let (gaps, gaps_saturated) = self.sequence_gaps();
        document["sequence_gaps"] = json!(gaps.to_string());
        document["sequence_gaps_saturated"] = json!(gaps_saturated);
        document["queue_drops"] = json!(self.queue_drops.to_string());
        document["queue_drops_saturated"] = json!(self.queue_drops_saturated);
        document["named_gaps"] = Value::Array(
            self.named_gaps
                .iter()
                .map(|gap| {
                    json!({"category": gap.category, "reason": gap.reason,
                        "count": gap.count.to_string()})
                })
                .collect(),
        );
        document["broker_refusals"] = crate::broker_refusal::counts_json(&self.broker_refusals);
    }
}

/// Comma-separated lowercase identifiers, at most 16. The same rule covers
/// event types, event categories and artifact kinds.
pub fn names(text: &str, label: &str) -> Result<Vec<String>> {
    let values = text.split(',').map(str::to_owned).collect::<Vec<_>>();
    if values.len() > MAX_LIST
        || values.iter().any(|value| {
            value.is_empty()
                || value.len() > MAX_NAME
                || !value.as_bytes()[0].is_ascii_lowercase()
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
    {
        return Err(Error::bad(format!(
            "{label} must list 1 to {MAX_LIST} lowercase names separated by commas"
        )));
    }
    Ok(values)
}

/// Exact-match selection over stored event fields.
#[derive(Default)]
pub struct EventFilter {
    types: Vec<String>,
    categories: Vec<String>,
    ids: Vec<(&'static str, u64)>,
    since_ns: Option<u64>,
    until_ns: Option<u64>,
}
impl EventFilter {
    /// Exact type and identifier selection for an internal lookup.
    pub fn exact(types: &[&str], ids: Vec<(&'static str, u64)>) -> Self {
        Self {
            types: types.iter().map(|t| (*t).to_owned()).collect(),
            ids,
            ..Self::default()
        }
    }
    pub fn matches(&self, event: &Value) -> bool {
        let named = |names: &[String], value: &Value| {
            names.is_empty()
                || value
                    .as_str()
                    .is_some_and(|text| names.iter().any(|n| n == text))
        };
        let time = event_window::unsigned(&event["monotonic_time_ns"]);
        named(&self.types, &event["type"])
            && named(&self.categories, &event["category"])
            && self
                .ids
                .iter()
                .all(|(field, value)| event_window::unsigned(&event[*field]) == Some(*value))
            && self
                .since_ns
                .is_none_or(|since| time.is_some_and(|time| time >= since))
            && self
                .until_ns
                .is_none_or(|until| time.is_some_and(|time| time < until))
    }
    /// Whether a page can hold a debugger observation that names its own
    /// frame (listener, timer callback or throw site), whose resolution
    /// depends on the artifact manifest and the request index as well.
    /// Those three are runtime records with no request ID, so a network or
    /// request read, as Traffic's store reads are, holds none.
    pub fn may_hold_sites(&self) -> bool {
        let typed = self.types.is_empty()
            || self.types.iter().any(|kind| {
                matches!(
                    kind.as_str(),
                    "listener_dispatch" | "timer_observation" | "exception_observation"
                )
            });
        let runtime = self.categories.is_empty() || self.categories.iter().any(|c| c == "runtime");
        let requestless = self
            .ids
            .iter()
            .all(|(field, value)| *field != "request_id" || *value == 0);
        typed && runtime && requestless
    }
    pub fn echo(&self) -> Value {
        let mut object = Map::new();
        if !self.types.is_empty() {
            object.insert("type".into(), json!(self.types));
        }
        if !self.categories.is_empty() {
            object.insert("category".into(), json!(self.categories));
        }
        for (field, value) in &self.ids {
            object.insert((*field).into(), json!(value.to_string()));
        }
        if let Some(since) = self.since_ns {
            object.insert("since_ns".into(), json!(since.to_string()));
        }
        if let Some(until) = self.until_ns {
            object.insert("until_ns".into(), json!(until.to_string()));
        }
        Value::Object(object)
    }
}

/// Filter and cursor keys accepted by the filtered event routes.
pub const EVENT_QUERY_KEYS: [&str; 15] = [
    "type",
    "category",
    "session_id",
    "navigation_id",
    "frame_id",
    "tab_id",
    "process_id",
    "artifact_id",
    "request_id",
    "parent_event_id",
    "sequence_number",
    "since_ns",
    "until_ns",
    "after",
    "before",
];

pub fn event_filter(q: &Query) -> Result<EventFilter> {
    let mut filter = EventFilter::default();
    if let Some(text) = q.one("type")? {
        filter.types = names(text, "type")?;
    }
    if let Some(text) = q.one("category")? {
        filter.categories = names(text, "category")?;
    }
    for field in EVENT_ID_FIELDS {
        if q.one(field)?.is_some() {
            filter.ids.push((field, q.number(field, None, 64, false)?));
        }
    }
    if q.one("since_ns")?.is_some() {
        filter.since_ns = Some(q.number("since_ns", None, 64, false)?);
    }
    if q.one("until_ns")?.is_some() {
        filter.until_ns = Some(q.number("until_ns", None, 64, false)?);
    }
    Ok(filter)
}

/// `after` or `before`, never both. `None` means the newest records.
pub fn cursor(q: &Query) -> Result<Cursor> {
    match (q.one("after")?, q.one("before")?) {
        (Some(_), Some(_)) => Err(Error::bad("Pass after or before, not both")),
        (Some(_), None) => Ok(Cursor::After(q.number("after", None, 64, false)?)),
        (None, Some(_)) => Ok(Cursor::Before(q.number("before", None, 64, false)?)),
        (None, None) => Ok(Cursor::Tail),
    }
}

/// A damaged line is not bounded by the record size. This keeps its read
/// bounded while still counting a torn or corrupted line of any likely size.
pub const DAMAGED_LINE_BYTES: usize = 1024 * 1024;

/// The event on one stored line, or `None` for a line that cannot be one.
fn stored_event(line: &[u8]) -> Option<Value> {
    (line.len() <= EVENT_RECORD_BYTES)
        .then(|| serde_json::from_slice::<Value>(line).ok())
        .flatten()
        .filter(|event| validate_event(event).is_ok())
}

/// Parses, validates and tallies one stored event and returns it when the
/// filter selects it. A line that cannot be read is counted and skipped, as the
/// request index does, so a torn record cannot fail a whole filtered read.
pub fn event_visitor<'a>(
    filter: &'a EventFilter,
    tally: &'a mut Tally,
) -> impl FnMut(&[u8]) -> Result<Option<Value>> + 'a {
    move |line| {
        let event = stored_event(line).filter(|event| tally.record(event).is_ok());
        Ok(match event {
            Some(event) => filter.matches(&event).then_some(event),
            None => {
                tally.malformed_lines += 1;
                None
            }
        })
    }
}

/// Parses and validates one stored event without failing the read: a line that
/// is unreadable or invalid is counted and skipped, as the request index does.
fn tolerant_visitor<'a>(
    filter: &'a EventFilter,
    malformed: &'a mut u64,
) -> impl FnMut(&[u8]) -> Result<Option<Value>> + 'a {
    move |line| {
        let event = stored_event(line);
        Ok(match event {
            Some(event) => filter.matches(&event).then_some(event),
            None => {
                *malformed += 1;
                None
            }
        })
    }
}

/// One page that reads past damaged lines and counts them.
pub fn read_tolerant(
    path: &Path,
    cursor: Cursor,
    limit: usize,
    budget: u64,
    filter: &EventFilter,
) -> Result<(Page, u64)> {
    let mut malformed = 0;
    let page = read_page(
        path,
        cursor,
        limit,
        budget,
        DAMAGED_LINE_BYTES,
        tolerant_visitor(filter, &mut malformed),
    )?;
    Ok((page, malformed))
}

/// A filtered event page in the `Events` document shape. The polling-only
/// network window is empty here: select network records with `category`.
pub fn events_document(
    page: &Page,
    tally: &Tally,
    filter: &EventFilter,
    cursor: Cursor,
    limit: usize,
) -> Value {
    let direction = if matches!(cursor, Cursor::After(_)) {
        "forward"
    } else {
        "backward"
    };
    let mut query = page.paging(direction, limit);
    query["filters"] = filter.echo();
    query["malformed_lines"] = json!(tally.malformed_lines());
    let mut document = json!({
        "count": page.records.len(),
        "event_window": {
            "scope": page.scope(),
            "scan_start": page.scan_start.to_string(),
            "scan_end": page.scan_end.to_string(),
            "scan_limit": event_window::SCAN_BYTES,
            "events_limited": page.limited,
            "network_events_limited": false
        },
        "query": query,
        "network_events": [],
    });
    tally.write(&mut document);
    let mut events = page.records.clone();
    annotate_events(&mut events);
    document["events"] = Value::Array(events);
    document
}

/// Puts the decoded Wasm observation, JavaScript invocation, broker refusal or
/// compiled script object beside each payload of an event page, as every page that returns
/// events shows it.
/// Debugger observations are decoded by the filtered and waiting reads only
/// (`request_stack::ObservationSites`): the UI's polling window does not use
/// them, and they would grow its body by a third.
pub(crate) fn annotate_events(events: &mut [Value]) {
    crate::vm_opcode::annotate_wasm_observations(events);
    crate::js_invocation::annotate(events);
    crate::broker_refusal::annotate(events);
    crate::compiled_script::annotate(events);
}

/// The waiting read stops at this many concurrent callers rather than queue.
pub const MAX_WAITERS: usize = 8;
pub const MAX_WAIT_MS: u64 = 60_000;

pub fn wait_timeout(q: &Query) -> Result<u64> {
    let timeout = q.number("timeout_ms", Some("10000"), 64, true)?;
    if timeout > MAX_WAIT_MS {
        return Err(Error::bad(format!(
            "timeout_ms must be between 1 and {MAX_WAIT_MS}"
        )));
    }
    Ok(timeout)
}

pub fn waiters_full() -> Error {
    Error::new(503, "Too many waiting event reads; retry explicitly").with_code(Code::ResourceLimit)
}

/// Where a wait without `after` begins: the end of the complete records now,
/// so only records written after the call are returned.
pub fn current_boundary(path: &Path) -> Result<u64> {
    let mut file = match evidence::regular_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(0);
    }
    last_boundary(&mut file, length, EVENT_RECORD_BYTES)
}

#[cfg(test)]
mod tests;
