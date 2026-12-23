//! Where the records of many requests lie, found in one walk over the store.
//! Requests run beside each other, so their byte ranges overlap: reading each
//! range for itself reads the same bytes once per request, which was 3.5 GB of
//! a store of 30 MB.
use super::{EVENT_RECORD_BYTES, RecordRange, detail::visit_lines_at, page, stored_event};
use crate::{
    error::{Error, Result},
    event_window, evidence,
};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    path::Path,
};

/// Lines between two questions whether the walk is still wanted.
const LINES: u64 = 1024;

/// One request and the bytes of the store that hold its records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestBytes {
    pub session: u64,
    pub request: u64,
    pub first: u64,
    pub end: u64,
}

impl RequestBytes {
    /// Two rows can have the same one: a renderer and the browser count their
    /// requests separately. Their bytes tell them apart.
    fn key(self) -> (u64, u64) {
        (self.session, self.request)
    }
}

/// One record, and the artifact it names.
struct Place {
    at: RecordRange,
    artifact: Option<u64>,
}

/// Where the records are of the requests that are looked for, in the bytes
/// that were walked so far. No byte is walked twice, however often `walk` is
/// called: while a session is captured a request gets more records, and only
/// those are new to it.
pub struct Places {
    found: HashMap<(u64, u64), Vec<Place>>,
    /// The end of each walked range by its first byte. No two touch.
    walked: BTreeMap<u64, u64>,
}

impl Places {
    /// Looks for these requests, whose records are found wherever `walk` reads.
    pub fn of(requests: impl IntoIterator<Item = RequestBytes>) -> Self {
        let requests = requests.into_iter();
        Self {
            found: requests.map(|of| (of.key(), Vec::new())).collect(),
            walked: BTreeMap::new(),
        }
    }

    /// Reads what was not read yet of the bytes of these requests, forward.
    /// `wanted` ends it with an error, and so does a store that no longer
    /// holds the bytes.
    pub fn walk(
        &mut self,
        store: &Path,
        requests: impl IntoIterator<Item = RequestBytes>,
        mut wanted: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let ranges = requests.into_iter().map(|of| (of.first, of.end));
        let mut ranges: Vec<(u64, u64)> = ranges.collect();
        ranges.sort_unstable();
        ranges.dedup_by(|next, last| {
            let joined = next.0 <= last.1;
            if joined {
                last.1 = last.1.max(next.1);
            }
            joined
        });
        let mut opened: Option<File> = None;
        for (first, end) in ranges {
            for (from, to) in self.unwalked(first, end) {
                let file = match &mut opened {
                    Some(file) => file,
                    None => opened.insert(evidence::regular_file(store)?),
                };
                let read = self.read(file, from, to, &mut wanted);
                // One that was emptied meanwhile fails the read or cuts it short.
                if file.metadata()?.len() < to {
                    return Err(store_changed());
                }
                read?;
                self.note(from, to);
            }
        }
        Ok(())
    }

    fn read(
        &mut self,
        file: &mut File,
        from: u64,
        to: u64,
        wanted: &mut impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let length = file.metadata()?.len();
        if !page::is_boundary(file, length, from)? {
            return Err(store_changed());
        }
        let mut lines = 0;
        page::forward(
            file,
            length,
            from,
            to - from,
            EVENT_RECORD_BYTES,
            &mut |first, line| {
                // Behind a line past the record bound the reader goes on to the
                // end of its piece. What starts there is for a later walk.
                if first >= to {
                    return Ok(false);
                }
                if lines % LINES == 0 {
                    wanted()?;
                }
                lines += 1;
                // Of such a line only the start is here, and it is no record.
                if line.len() <= EVENT_RECORD_BYTES
                    && let Some((request, artifact)) = owner(line)
                    && let Some(places) = self.found.get_mut(&request)
                {
                    let at = RecordRange {
                        first,
                        end: first + line.len() as u64 + 1,
                        indexed: true,
                    };
                    places.push(Place { at, artifact });
                }
                Ok(true)
            },
        )?;
        Ok(())
    }

    /// The parts of `[first, end)` that were not walked, in order.
    fn unwalked(&self, first: u64, end: u64) -> Vec<(u64, u64)> {
        let before = self.walked.range(..first).next_back();
        let mut at = before.map_or(first, |(_, to)| first.max(*to));
        let mut parts = Vec::new();
        for (from, to) in self.walked.range(first..end.max(first)) {
            if at < *from {
                parts.push((at, *from));
            }
            at = at.max(*to);
        }
        if at < end {
            parts.push((at, end));
        }
        parts
    }

    fn note(&mut self, mut first: u64, mut end: u64) {
        while let Some((&from, &to)) = self.walked.range(..=end).next_back()
            && to >= first
        {
            self.walked.remove(&from);
            (first, end) = (first.min(from), end.max(to));
        }
        self.walked.insert(first, end);
    }

    /// The places in the bytes of this request, oldest first, or None when it
    /// is not looked for or not all of its bytes were walked.
    fn places(&self, of: RequestBytes) -> Option<Vec<&Place>> {
        let found = self.found.get(&of.key())?;
        if !self.unwalked(of.first, of.end).is_empty() {
            return None;
        }
        let within = |place: &&Place| of.first <= place.at.first && place.at.end <= of.end;
        let mut places: Vec<&Place> = found.iter().filter(within).collect();
        // Bytes that come first in the store can have been walked last.
        places.sort_unstable_by_key(|place| place.at.first);
        Some(places)
    }

    /// Every record of one request, oldest first, as `read_request_range`
    /// answers it. One that was not looked for is found for itself. A record
    /// that is not at its place any more is an error, never left out.
    pub fn records(&self, store: &Path, of: RequestBytes) -> Result<Vec<Value>> {
        let Some(places) = self.places(of) else {
            let mut alone = Self::of([of]);
            alone.walk(store, [of], || Ok(()))?;
            return alone.records(store, of);
        };
        if places.is_empty() {
            return Ok(Vec::new());
        }
        let mut records = Vec::with_capacity(places.len());
        let ranges: Vec<RecordRange> = places.iter().map(|place| place.at).collect();
        visit_lines_at(&mut evidence::regular_file(store)?, &ranges, |line| {
            let ours = |line: &&[u8]| owner(line).is_some_and(|(request, _)| request == of.key());
            let line = line.filter(ours).ok_or_else(store_changed)?;
            records.extend(stored_event(line));
            Ok(())
        })?;
        Ok(records)
    }

    /// The artifacts the records of one request name, as far as its bytes were
    /// walked.
    pub fn artifacts(&self, of: RequestBytes) -> Vec<u64> {
        let places = self.places(of).unwrap_or_default();
        places.iter().filter_map(|place| place.artifact).collect()
    }
}

/// The error of a read that goes on for a while and whose store was emptied or
/// replaced under it: what it named before is not there any more.
pub fn store_changed() -> Error {
    Error::conflict(
        "The event store or its index was cleared or replaced while it was read. Start this read again.",
    )
}

/// The session and the request a stored line names, and the artifact. An
/// artifact of 0 is none.
fn owner(line: &[u8]) -> Option<((u64, u64), Option<u64>)> {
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
    Some(((session?, request?), artifact.filter(|id| *id != 0)))
}

#[cfg(test)]
mod tests;
