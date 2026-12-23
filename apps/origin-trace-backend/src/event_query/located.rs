//! Where the records of many requests stand, found in one walk of the store.
//!
//! The byte ranges of requests that ran at the same time overlap: those of a
//! session with 1,200 requests add up to more than a hundred times its store.
//! Read one after another, each is parsed whole for the few records in it.
use super::{
    EVENT_RECORD_BYTES, EventFilter, RecordRange, page::require_boundary, read_request_range,
    visit_records_at,
};
use crate::{error::Result, event_window::unsigned, evidence};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

/// A request by its session and its own number, as a row's records name it.
pub type RequestKey = (u64, u64);

struct Found {
    /// The bytes that were looked through for it.
    range: RecordRange,
    records: Vec<RecordRange>,
}

/// The places of the records of some requests.
#[derive(Default)]
pub struct RequestRecords(HashMap<RequestKey, Found>);

impl RequestRecords {
    /// Finds every record of these requests in the bytes given for each. No byte
    /// of the store is read twice.
    pub fn find(store: &Path, requests: &[(RequestKey, RecordRange)]) -> Result<Self> {
        let mut found: HashMap<RequestKey, Found> = HashMap::new();
        for (key, range) in requests {
            let one = found.entry(*key).or_insert_with(|| Found {
                range: *range,
                records: Vec::new(),
            });
            one.range.first = one.range.first.min(range.first);
            one.range.end = one.range.end.max(range.end);
        }
        let file = match evidence::regular_file(store) {
            // `read` says what a store that is not there means for its request.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            other => other?,
        };
        let length = file.metadata()?.len();
        let mut file = BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        for range in merged(found.values().map(|one| one.range)) {
            require_boundary(file.get_mut(), length, range.first)?;
            file.seek(SeekFrom::Start(range.first))?;
            let mut at = range.first;
            while at < range.end {
                line.clear();
                let most = EVENT_RECORD_BYTES as u64 + 2;
                let mut size = (&mut file).take(most).read_until(b'\n', &mut line)? as u64;
                if line.last() != Some(&b'\n') {
                    // Too long for a record, or the end of a store that shrank.
                    size += file.skip_until(b'\n')? as u64;
                    if size == 0 {
                        break;
                    }
                } else if let Some(one) = key_of(&line).and_then(|key| found.get_mut(&key)) {
                    one.records.push(RecordRange {
                        first: at,
                        end: at + size,
                        indexed: true,
                    });
                }
                at += size;
            }
        }
        Ok(Self(found))
    }

    /// The records of one request in `range`, oldest first, as
    /// [`read_request_range`] reads them. What was not looked through, because
    /// the request got more records since, is read here.
    pub fn read(&self, store: &Path, key: RequestKey, range: RecordRange) -> Result<Vec<Value>> {
        let ids = vec![("session_id", key.0), ("request_id", key.1)];
        let filter = EventFilter::exact(&[], ids);
        let found = self.0.get(&key);
        let Some(found) = found.filter(|found| found.range.first <= range.first) else {
            return Ok(read_request_range(store, range, &filter)?.records);
        };
        let within = |place: &&RecordRange| place.first >= range.first && place.end <= range.end;
        let places: Vec<RecordRange> = found.records.iter().filter(within).copied().collect();
        let mut records = Vec::with_capacity(places.len());
        visit_records_at(store, &places, |event| {
            if filter.matches(&event) {
                records.push(event);
            }
        })?;
        if range.end > found.range.end {
            let rest = RecordRange {
                first: found.range.end.max(range.first),
                ..range
            };
            records.extend(read_request_range(store, rest, &filter)?.records);
        }
        Ok(records)
    }
}

/// The same bytes in order and each once.
fn merged(ranges: impl Iterator<Item = RecordRange>) -> Vec<RecordRange> {
    let mut ranges: Vec<_> = ranges.filter(|range| range.first < range.end).collect();
    ranges.sort_unstable_by_key(|range| range.first);
    let mut merged: Vec<RecordRange> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.first <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// The request a line names. Whether it is a record is seen when it is read.
fn key_of(line: &[u8]) -> Option<RequestKey> {
    #[derive(Deserialize)]
    struct Ids {
        #[serde(default)]
        session_id: Value,
        #[serde(default)]
        request_id: Value,
    }
    let ids = serde_json::from_slice(line).or_else(|_| {
        // A name that stands twice is refused above, and the last one is read
        // when the whole record is.
        serde_json::from_slice::<Value>(line).map(|event| Ids {
            session_id: event["session_id"].clone(),
            request_id: event["request_id"].clone(),
        })
    });
    let ids: Ids = ids.ok()?;
    Some((unsigned(&ids.session_id)?, unsigned(&ids.request_id)?))
}

#[cfg(test)]
mod tests;
