//! Per-request detail reads over the request index's byte ranges, and what
//! each read covered.
use super::{
    Coverage, Cursor, EVENT_RECORD_BYTES, EventFilter, Page, RecordRange, SCAN_BYTES,
    read_tolerant, stored_event,
};
use crate::{error::Result, evidence};
use serde_json::Value;
use std::{
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::Path,
};

/// The records of one detail read and what that read covered.
pub struct Detail {
    pub records: Vec<Value>,
    pub coverage: Coverage,
}

fn coverage(
    page: &Page,
    range: Option<RecordRange>,
    found_newest: bool,
    malformed_lines: u64,
) -> Coverage {
    // The newest record of a request's bytes is the whole answer about them.
    let covered = match range {
        Some(range) => {
            range.indexed
                && (found_newest || (page.scan_start <= range.first && page.scan_end >= range.end))
        }
        // A Tail read starts at the last newline. Bytes after it are a record
        // still being written, or torn when the writer stopped, not unread ones.
        None => page.scan_start == 0,
    };
    Coverage {
        scope: match (covered, range) {
            (false, _) => "bounded_range",
            (true, Some(_)) => "request_range",
            (true, None) => "store",
        },
        complete: covered || found_newest,
        scan_start: page.scan_start,
        scan_end: page.scan_end,
        store_end: page.store_end,
        limited: page.limited && !covered && !found_newest,
        budget_exhausted: page.exhausted && !covered && !found_newest,
        malformed_lines,
        unterminated_tail_bytes: if range.is_none() {
            page.store_end - page.scan_end
        } else {
            0
        },
    }
}

pub(super) fn read_detail(
    store: &Path,
    range: Option<RecordRange>,
    limit: usize,
    filter: &EventFilter,
    budget: u64,
    newest: bool,
) -> Result<Detail> {
    let cursor = match (range, newest) {
        // When the budget holds the whole range the newest read is exact.
        (Some(range), true) if range.end - range.first <= budget => Cursor::Before(range.end),
        // A longer range would be read backward from the wrong end: a record
        // written once at a request's start would sit past the budget, and the
        // read would fail after using the whole budget. Reading forward finds
        // it in the request's first bytes and stops there.
        (Some(range), _) => Cursor::After(range.first),
        (None, _) => Cursor::Tail,
    };
    let budget = range.map_or(budget, |range| budget.min(range.end - range.first));
    let (page, malformed) = read_tolerant(store, cursor, limit, budget, filter)?;
    let coverage = coverage(&page, range, newest && !page.records.is_empty(), malformed);
    Ok(Detail {
        records: page.records,
        coverage,
    })
}

/// Records of one request, oldest first: its indexed byte range when the index
/// names one, else the newest bytes of the store within the scan budget.
pub fn read_request_records(
    store: &Path,
    range: Option<RecordRange>,
    limit: usize,
    filter: &EventFilter,
) -> Result<Detail> {
    read_detail(store, range, limit, filter, SCAN_BYTES, false)
}

/// Every record of one request in its whole indexed byte range, oldest first,
/// with no record count or byte budget: an export reads all of it, and one
/// request's records are what it holds.
pub fn read_request_range(
    store: &Path,
    range: RecordRange,
    filter: &EventFilter,
) -> Result<Detail> {
    read_detail(store, Some(range), usize::MAX, filter, u64::MAX, false)
}

/// Each record at the byte ranges the request index located, each one whole
/// line, handed to `each` in range order with one open file instead of a
/// scan, so a whole session's records stream through; and how many ranges no
/// longer held a valid record.
pub fn visit_records_at(
    store: &Path,
    ranges: &[RecordRange],
    mut each: impl FnMut(Value),
) -> Result<u64> {
    if ranges.is_empty() {
        return Ok(0);
    }
    let mut malformed = 0;
    visit_lines_at(&mut evidence::regular_file(store)?, ranges, |line| {
        match line.and_then(stored_event) {
            Some(event) => each(event),
            None => malformed += 1,
        }
        Ok(())
    })?;
    Ok(malformed)
}

/// The line at each of these byte ranges, without its newline, or None where
/// the store holds none that long.
pub(super) fn visit_lines_at(
    file: &mut File,
    ranges: &[RecordRange],
    mut each: impl FnMut(Option<&[u8]>) -> Result<()>,
) -> Result<()> {
    let length = file.metadata()?.len();
    let mut line = Vec::new();
    for range in ranges {
        let size = range.end.saturating_sub(range.first);
        if size == 0 || size > EVENT_RECORD_BYTES as u64 + 1 || range.end > length {
            each(None)?;
            continue;
        }
        line.resize(size as usize, 0);
        file.seek(SeekFrom::Start(range.first))?;
        match file.read_exact(&mut line) {
            Ok(()) => each(Some(line.strip_suffix(b"\n").unwrap_or(&line)))?,
            // Cut since its length was read.
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => each(None)?,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// The newest matching record, from the request's range when the index names
/// one. A range longer than the scan budget is read forward instead, which is
/// exact for a record the request writes once.
pub fn read_newest_record(
    store: &Path,
    range: Option<RecordRange>,
    filter: &EventFilter,
) -> Result<Detail> {
    read_detail(store, range, 1, filter, SCAN_BYTES, true)
}
