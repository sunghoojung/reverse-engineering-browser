//! Where the records of many requests lie, found in one walk over the store.
//! Requests run beside each other, so their byte ranges overlap: reading each
//! range for itself reads the same bytes once per request, which was 3.5 GB of
//! a store of 30 MB.
use super::{
    EVENT_RECORD_BYTES, EventFilter, RecordRange, page, read_request_range, visit_records_at,
};
use crate::{error::Result, event_window, evidence};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{collections::HashMap, path::Path};

/// Lines between two questions whether the walk is still wanted.
const LINES: u64 = 1024;

/// One request and the bytes of the store that hold its records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestBytes {
    pub session: u64,
    pub request: u64,
    pub first: u64,
    pub end: u64,
}

/// The records of one request, and the artifacts they name.
#[derive(Default)]
struct Place {
    records: Vec<RecordRange>,
    artifacts: Vec<u64>,
}

/// Where the records are of the requests that were looked for.
#[derive(Default)]
pub struct Places(HashMap<RequestBytes, Place>);

impl Places {
    /// Walks the union of the requests' bytes once, forward. `wanted` ends it
    /// with an error.
    pub fn find(
        store: &Path,
        requests: impl IntoIterator<Item = RequestBytes>,
        mut wanted: impl FnMut() -> Result<()>,
    ) -> Result<Self> {
        // Two rows can have the same numbers: a renderer and the browser count
        // their requests separately.
        let mut found: HashMap<RequestBytes, Place> = requests
            .into_iter()
            .map(|request| (request, Place::default()))
            .collect();
        let mut rows: HashMap<(u64, u64), Vec<RequestBytes>> = HashMap::new();
        let mut ranges = Vec::with_capacity(found.len());
        for row in found.keys() {
            rows.entry((row.session, row.request))
                .or_default()
                .push(*row);
            ranges.push((row.first, row.end));
        }
        ranges.sort_unstable();
        ranges.dedup_by(|next, last| {
            let joined = next.0 <= last.1;
            if joined {
                last.1 = last.1.max(next.1);
            }
            joined
        });
        if ranges.is_empty() {
            return Ok(Self::default());
        }
        let mut file = evidence::regular_file(store)?;
        let length = file.metadata()?.len();
        let mut lines = 0;
        for (from, to) in ranges {
            page::require_boundary(&mut file, length, from)?;
            page::forward(
                &mut file,
                length,
                from,
                to - from,
                EVENT_RECORD_BYTES,
                &mut |start, line| {
                    if lines % LINES == 0 {
                        wanted()?;
                    }
                    lines += 1;
                    let end = start + line.len() as u64 + 1;
                    let Some((session, request, artifact)) = owner(line) else {
                        return Ok(true);
                    };
                    for row in rows.get(&(session, request)).into_iter().flatten() {
                        if row.first <= start && end <= row.end {
                            let place = found.entry(*row).or_default();
                            place.records.push(RecordRange {
                                first: start,
                                end,
                                indexed: true,
                            });
                            place.artifacts.extend(artifact);
                        }
                    }
                    Ok(true)
                },
            )?;
        }
        Ok(Self(found))
    }

    /// Every record of one request, oldest first, as `read_request_range`
    /// answers it, which reads a request that was not looked for.
    pub fn records(&self, store: &Path, of: RequestBytes) -> Result<Vec<Value>> {
        let Some(place) = self.0.get(&of) else {
            let ids = vec![("session_id", of.session), ("request_id", of.request)];
            let range = RecordRange {
                first: of.first,
                end: of.end,
                indexed: true,
            };
            return Ok(read_request_range(store, range, &EventFilter::exact(&[], ids))?.records);
        };
        let mut records = Vec::with_capacity(place.records.len());
        visit_records_at(store, &place.records, |record| records.push(record))?;
        Ok(records)
    }

    /// The artifacts the records of one request name.
    pub fn artifacts(&self, of: RequestBytes) -> &[u64] {
        self.0.get(&of).map_or(&[], |place| &place.artifacts)
    }
}

/// The session, the request and the artifact a stored line names. An artifact
/// of 0 is none.
fn owner(line: &[u8]) -> Option<(u64, u64, Option<u64>)> {
    #[derive(Deserialize)]
    struct Owner<'a> {
        #[serde(borrow)]
        session_id: &'a RawValue,
        #[serde(borrow)]
        request_id: &'a RawValue,
        #[serde(borrow)]
        artifact_id: Option<&'a RawValue>,
    }
    let number = |raw: &RawValue| event_window::unsigned_text(raw.get().trim_matches('"'));
    let (session, request, artifact) = match serde_json::from_slice::<Owner>(line) {
        Ok(owner) => (
            number(owner.session_id),
            number(owner.request_id),
            owner.artifact_id.and_then(number),
        ),
        // Neither field, or one of them twice: as every other read takes it.
        Err(_) => {
            let event = serde_json::from_slice::<Value>(line).ok()?;
            let number = |field: &str| event_window::unsigned(&event[field]);
            (
                number("session_id"),
                number("request_id"),
                number("artifact_id"),
            )
        }
    };
    Some((session?, request?, artifact.filter(|id| *id != 0)))
}
