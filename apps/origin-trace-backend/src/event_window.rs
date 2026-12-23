//! Bounded, byte-verified polling of the append-only evidence store.
//!
//! The cache is an optimization, never an authority: every poll reads at most
//! 64 MiB plus the predecessor byte and checks the exact overlap before reuse.
//! Small per-record summaries are reused on a sliding tail; JSON trees are kept
//! only for the two independent newest-event windows.
use crate::{
    broker_refusal::{self, RefusalCount},
    error::{Error, Result},
    evidence,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::Metadata,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub const SCAN_BYTES: usize = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 4096;
const MAX_EVENTS: usize = 5000;
// Damaged lines remembered between polls. A store with more of them is parsed
// again on every poll, which is slower but keeps the cache bounded.
const MAX_REMEMBERED_DAMAGED: usize = 65_536;

#[derive(Debug, PartialEq)]
pub struct EventWindow {
    pub events: Vec<Value>,
    pub network_events: Vec<Value>,
    pub sequence_gaps: u64,
    pub sequence_gaps_saturated: bool,
    pub queue_drops: u64,
    pub queue_drops_saturated: bool,
    pub named_gaps: Vec<NamedGap>,
    /// Records the broker refused at validation, by category and reason.
    pub broker_refusals: Vec<RefusalCount>,
    pub coverage: Value,
}

/// Gap markers in one category whose payload names a producer reason, such as
/// `native_wasm_dispatch_budget_incomplete`, in first-seen order.
#[derive(Debug, PartialEq)]
pub struct NamedGap {
    pub category: String,
    pub reason: String,
    pub count: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    created: Option<std::time::SystemTime>,
}
impl Identity {
    fn of(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                created: metadata.created().ok(),
            }
        }
    }
}

struct Record {
    start: u64,
    end: u64,
    terminated: bool,
    stream: (u64, u64),
    sequence: u64,
    drops: u64,
    // Category and reason; rare, so boxed to keep ordinary summaries small.
    named_gap: Option<Box<(String, String)>>,
    // Category and reason of a broker refusal; rare as well.
    refusal: Option<Box<(String, &'static str)>>,
    network: bool,
    event: Option<Value>,
}
struct Snapshot {
    identity: Identity,
    start: u64,
    end: u64,
    predecessor: Option<u8>,
    bytes: Vec<u8>,
    records: Vec<Record>,
    // Start offsets of terminated lines skipped as unreadable or invalid.
    damaged: Vec<u64>,
}
impl Snapshot {
    fn overlaps(&self, newer: &Self) -> bool {
        if self.identity != newer.identity
            || newer.start < self.start
            || newer.end < self.end
            || newer.start > self.end
        {
            return false;
        }
        let offset = (newer.start - self.start) as usize;
        let predecessor = if offset == 0 {
            self.predecessor
        } else {
            self.bytes.get(offset - 1).copied()
        };
        predecessor == newer.predecessor
            && self.bytes[offset..] == newer.bytes[..(self.end - newer.start) as usize]
    }
}

pub struct EventWindowCache {
    snapshot: Option<Snapshot>,
    maximum_bytes: usize,
    #[cfg(test)]
    parsed_records: usize,
}
impl Default for EventWindowCache {
    fn default() -> Self {
        Self {
            snapshot: None,
            maximum_bytes: SCAN_BYTES,
            #[cfg(test)]
            parsed_records: 0,
        }
    }
}
impl EventWindowCache {
    pub fn read(
        &mut self,
        path: &Path,
        limit: usize,
        validate: fn(&Value) -> Result<()>,
        end: Option<u64>,
    ) -> Result<EventWindow> {
        // Any failure invalidates the previous snapshot, including partial tails.
        let previous = self.snapshot.take();
        #[cfg(test)]
        {
            self.parsed_records = 0;
        }
        let mut snapshot = match read_tail(path, self.maximum_bytes, end)? {
            Some(snapshot) => snapshot,
            None => return Ok(summarize(&mut [], 0, 0, self.maximum_bytes, limit, &[], 0)?.0),
        };
        let skip = if snapshot.start == 0 || snapshot.predecessor == Some(b'\n') {
            0
        } else {
            // Never discard a whole valid boundary record or parse a truncated
            // prefix as a record, even if its suffix happens to be valid JSON.
            snapshot
                .bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(snapshot.bytes.len(), |n| n + 1)
        };
        // A prefix longer than any record is the end of a damaged line, not a
        // record the scan happened to cut through.
        let mut damaged_lines = u64::from(skip > MAX_RECORD_BYTES + 1);
        let first = snapshot.start + skip as u64;
        let mut parse_from = first;
        if let Some(mut old) = previous.filter(|old| old.overlaps(&snapshot)) {
            old.records
                .retain(|record| record.start >= first && record.terminated);
            if let Some(last) = old.records.last() {
                parse_from = last.end;
            }
            snapshot.records = old.records;
            // Lines past the resume point are read and counted again below.
            old.damaged
                .retain(|start| (first..parse_from).contains(start));
            snapshot.damaged = old.damaged;
        }
        damaged_lines += snapshot.damaged.len() as u64;
        let mut remember = true;
        let mut position = (parse_from - snapshot.start) as usize;
        while position < snapshot.bytes.len() {
            let rest = &snapshot.bytes[position..];
            let newline = rest.iter().position(|byte| *byte == b'\n');
            let length = newline.unwrap_or(rest.len());
            let end = position + length + usize::from(newline.is_some());
            let line = &rest[..length];
            if !line.iter().all(u8::is_ascii_whitespace) {
                let Some(event) = readable_event(line, validate) else {
                    // A torn tail still being written is neither damage nor a record.
                    if newline.is_some() || length > MAX_RECORD_BYTES {
                        damaged_lines += 1;
                        if newline.is_some() {
                            if snapshot.damaged.len() < MAX_REMEMBERED_DAMAGED {
                                snapshot.damaged.push(snapshot.start + position as u64);
                            } else {
                                remember = false;
                            }
                        }
                    }
                    position = end;
                    continue;
                };
                // `readable_event` proved these parse.
                let session = unsigned(&event["session_id"]).ok_or_else(malformed)?;
                let process = unsigned(&event["process_id"]).ok_or_else(malformed)?;
                let sequence = unsigned(&event["sequence_number"]).ok_or_else(malformed)?;
                let (drops, named_gap) = if event["type"] == "gap" {
                    (dropped_records(&event), named_gap(&event))
                } else {
                    (0, None)
                };
                let refusal = broker_refusal::reason(&event)
                    .map(|(category, reason)| Box::new((category.to_owned(), reason)));
                snapshot.records.push(Record {
                    start: snapshot.start + position as u64,
                    end: snapshot.start + end as u64,
                    terminated: newline.is_some(),
                    stream: (session, process),
                    sequence,
                    drops,
                    named_gap,
                    refusal,
                    network: is_network(&event),
                    event: None,
                });
                #[cfg(test)]
                {
                    self.parsed_records += 1;
                }
            }
            position = end;
        }
        let (window, retained) = summarize(
            &mut snapshot.records,
            first,
            snapshot.end,
            self.maximum_bytes,
            limit,
            &snapshot.bytes[skip..],
            damaged_lines,
        )?;
        for (index, record) in snapshot.records.iter_mut().enumerate() {
            if !retained[index] {
                record.event = None;
            }
        }
        self.snapshot = remember.then_some(snapshot);
        Ok(window)
    }
}

// The event on one stored line, or `None` for a line that cannot be one, so
// one torn or corrupted record cannot fail every later poll of the store.
fn readable_event(line: &[u8], validate: fn(&Value) -> Result<()>) -> Option<Value> {
    if line.len() > MAX_RECORD_BYTES {
        return None;
    }
    let event: Value = serde_json::from_slice(line).ok()?;
    validate(&event).ok()?;
    unsigned(&event["session_id"])?;
    unsigned(&event["process_id"])?;
    unsigned(&event["sequence_number"])?;
    Some(event)
}

pub(crate) fn malformed() -> Error {
    Error::new(500, "The evidence store contains a malformed event")
}
pub(crate) fn unsigned(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => unsigned_text(text),
        _ => None,
    }
}
/// A canonical decimal: no sign, no leading zero, at most 20 digits.
pub(crate) fn unsigned_text(text: &str) -> Option<u64> {
    (!text.is_empty()
        && text.len() <= 20
        && (text.len() == 1 || !text.starts_with('0'))
        && text.bytes().all(|byte| byte.is_ascii_digit()))
    .then(|| text.parse().ok())
    .flatten()
}
/// The records a gap says a full queue dropped: the count it carries, or one
/// for a payload that is no count. 0 when it names a reason: a producer's own
/// omission is in `named_gaps` and is no queue drop. Any category: a renderer
/// drop takes the category of the last record drained before it.
pub(crate) fn dropped_records(event: &Value) -> u64 {
    if event["type"] != "gap" || named_gap(event).is_some() {
        return 0;
    }
    event["payload"]
        .as_str()
        .and_then(|text| hex::decode(text).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| unsigned(&Value::String(text)))
        .filter(|count| *count > 0)
        .unwrap_or(1)
}
// A lowercase letter, then lowercase letters, digits or underscores. A decimal
// drop count never matches, nor does page-shaped or truncated text.
fn identifier(bytes: &[u8], maximum: usize) -> bool {
    (1..=maximum).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
}
// A browser stage that refuses or stops sampling an observation writes its
// reason as the payload (protocol/native-wasm-dispatch-v1.md and the JS
// dispatch and guest contracts). That loss belongs to the marker's category.
pub(crate) fn named_gap(event: &Value) -> Option<Box<(String, String)>> {
    let category = event["category"].as_str()?;
    let reason = hex::decode(event["payload"].as_str()?).ok()?;
    if event["payload_truncated"] == true
        || !identifier(category.as_bytes(), 32)
        || !identifier(&reason, 128)
    {
        return None;
    }
    Some(Box::new((
        category.to_owned(),
        String::from_utf8(reason).ok()?,
    )))
}
fn is_network(event: &Value) -> bool {
    event["category"] == "network"
        && matches!(
            event["type"].as_str(),
            Some(
                "request_initiated"
                    | "request_started"
                    | "request_redirected"
                    | "response_started"
                    | "response_completed"
                    | "request_completed"
                    | "request_failed"
                    | "request_target"
                    | "request_body"
                    | "capture_exclusion"
                    | "tab_set"
                    | "request_tab_link"
                    | "request_extension_link"
                    | "response_body"
                    | "request_headers"
                    | "response_headers"
                    | "cookie_list"
                    | "request_initiator_stack"
                    | "navigation_initiator_link"
                    | "request_watch_match"
                    | "memory_cache_reuse"
                    | "websocket_recorder"
                    | "websocket_opened"
                    | "websocket_messages"
                    | "websocket_closed"
            )
        )
}
pub(crate) fn add(total: &mut u64, saturated: &mut bool, count: u64) {
    match total.checked_add(count) {
        Some(sum) => *total = sum,
        None => {
            *total = u64::MAX;
            *saturated = true;
        }
    }
}

fn read_tail(path: &Path, maximum: usize, bound: Option<u64>) -> Result<Option<Snapshot>> {
    let mut file = match evidence::regular_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(500, "Evidence store must be a regular file"));
    }
    let end = bound.map_or(metadata.len(), |bound| bound.min(metadata.len()));
    let start = end.saturating_sub(maximum as u64);
    let predecessor = if start == 0 {
        None
    } else {
        file.seek(SeekFrom::Start(start - 1))?;
        let mut byte = [0];
        file.read_exact(&mut byte)?;
        Some(byte[0])
    };
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; (end - start) as usize];
    // A fixed endpoint bounds work even while a producer continues appending.
    file.read_exact(&mut bytes)?;
    Ok(Some(Snapshot {
        identity: Identity::of(&metadata),
        start,
        end,
        predecessor,
        bytes,
        records: Vec::new(),
        damaged: Vec::new(),
    }))
}

fn summarize(
    records: &mut [Record],
    start: u64,
    end: u64,
    maximum: usize,
    limit: usize,
    bytes: &[u8],
    malformed_lines: u64,
) -> Result<(EventWindow, Vec<bool>)> {
    let limit = limit.min(MAX_EVENTS);
    let mut window = EventWindow {
        events: Vec::new(),
        network_events: Vec::new(),
        sequence_gaps: 0,
        sequence_gaps_saturated: false,
        queue_drops: 0,
        queue_drops_saturated: false,
        named_gaps: Vec::new(),
        broker_refusals: Vec::new(),
        coverage: Value::Null,
    };
    let mut marks: HashMap<(u64, u64), (u64, u64, HashSet<u64>)> = HashMap::new();
    let mut named_positions: HashMap<(String, String), usize> = HashMap::new();
    let mut retained = vec![false; records.len()];
    let general_start = records.len().saturating_sub(limit);
    let network_count = records.iter().filter(|record| record.network).count();
    let mut network_skip = network_count.saturating_sub(limit);
    for (index, record) in records.iter_mut().enumerate() {
        let stream = marks
            .entry(record.stream)
            .or_insert_with(|| (record.sequence, record.sequence, HashSet::new()));
        stream.0 = stream.0.min(record.sequence);
        stream.1 = stream.1.max(record.sequence);
        stream.2.insert(record.sequence);
        add(
            &mut window.queue_drops,
            &mut window.queue_drops_saturated,
            record.drops,
        );
        if let Some(named) = &record.named_gap {
            let gaps = &mut window.named_gaps;
            match named_positions.get(named.as_ref()) {
                Some(&position) => gaps[position].count += 1,
                None => {
                    let (category, reason) = named.as_ref().clone();
                    named_positions.insert(named.as_ref().clone(), gaps.len());
                    gaps.push(NamedGap {
                        category,
                        reason,
                        count: 1,
                    });
                }
            }
        }
        if let Some(refusal) = &record.refusal {
            broker_refusal::count(&mut window.broker_refusals, &refusal.0, refusal.1, 1);
        }
        let keep_general = index >= general_start;
        let keep_network = record.network
            && if network_skip > 0 {
                network_skip -= 1;
                false
            } else {
                true
            };
        if keep_general || keep_network {
            if record.event.is_none() {
                let from = (record.start - start) as usize;
                let to = (record.end - start) as usize - usize::from(record.terminated);
                record.event =
                    Some(serde_json::from_slice(&bytes[from..to]).map_err(|_| malformed())?);
            }
            let event = record.event.as_ref().unwrap();
            if keep_general {
                window.events.push(event.clone());
            }
            if keep_network {
                window.network_events.push(event.clone());
            }
            retained[index] = true;
        }
    }
    // Count absent IDs inside observed bounds, independent of arrival order.
    for (low, high, seen) in marks.values() {
        add(
            &mut window.sequence_gaps,
            &mut window.sequence_gaps_saturated,
            high - low - (seen.len() as u64 - 1),
        );
    }
    // Older events are read with `before` from the oldest one this answer holds.
    let next_before = (general_start > 0 || start > 0).then(|| {
        records
            .get(general_start)
            .map_or(start, |record| record.start)
    });
    window.coverage = json!({
        "scope": if start == 0 { "store" } else { "bounded_tail" },
        "scan_start": start.to_string(), "scan_end": end.to_string(), "scan_limit": maximum,
        "events_limited": records.len() > limit, "network_events_limited": network_count > limit,
        "malformed_lines": malformed_lines,
        "next_before": next_before.map(|offset| offset.to_string()),
    });
    Ok((window, retained))
}

#[cfg(test)]
mod tests;
