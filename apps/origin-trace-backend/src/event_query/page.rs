//! One page of complete, newline-terminated records read forward or
//! backward from a record-boundary cursor within a byte budget.
use super::{Cursor, store_changed};
use crate::{
    error::{Error, Result},
    evidence,
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::Path,
};

const CHUNK: usize = 64 * 1024;

/// One page of matching records and the byte scope that produced it.
pub struct Page {
    pub records: Vec<Value>,
    /// Half-open byte scope of every record read, matched or not.
    pub scan_start: u64,
    pub scan_end: u64,
    /// File length when the read started.
    pub store_end: u64,
    /// Reading stopped because `limit` records matched.
    pub limited: bool,
    /// Reading stopped because the byte budget ran out.
    pub exhausted: bool,
}
impl Page {
    fn empty(cursor: u64, store_end: u64) -> Self {
        Self {
            records: Vec::new(),
            scan_start: cursor,
            scan_end: cursor,
            store_end,
            limited: false,
            exhausted: false,
        }
    }
    /// Paging fields shared by every filtered read.
    pub fn paging(&self, direction: &str, limit: usize) -> Value {
        json!({
            "direction": direction,
            "limit": limit,
            "returned": self.records.len(),
            "store_end": self.store_end.to_string(),
            "next_after": self.scan_end.to_string(),
            "next_before": (self.scan_start > 0).then(|| self.scan_start.to_string()),
            "limited": self.limited,
            "budget_exhausted": self.exhausted,
        })
    }
    pub fn scope(&self) -> &'static str {
        if self.scan_start == 0 && self.scan_end == self.store_end {
            "store"
        } else {
            "bounded_range"
        }
    }
}

/// Reads one page of records from a JSONL store. `visit` parses, validates and
/// accounts for each record and returns it when the filter selects it. A line
/// longer than `max_record` is damage that hides only itself: `visit` gets its
/// first `max_record + 1` bytes to count, and the lines around it are read.
pub fn read_page(
    path: &Path,
    cursor: Cursor,
    limit: usize,
    budget: u64,
    max_record: usize,
    mut visit: impl FnMut(&[u8]) -> Result<Option<Value>>,
) -> Result<Page> {
    let mut file = match evidence::regular_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return match cursor {
                Cursor::Tail | Cursor::After(0) | Cursor::Before(0) => Ok(Page::empty(0, 0)),
                _ => Err(cursor_error()),
            };
        }
        Err(error) => return Err(error.into()),
    };
    let length = file.metadata()?.len();
    let mut records = Vec::new();
    let mut limited = false;
    let mut select = |line: &[u8]| -> Result<bool> {
        if let Some(record) = visit(line)? {
            records.push(record);
            if records.len() >= limit {
                limited = true;
                return Ok(false);
            }
        }
        Ok(true)
    };
    let page = match cursor {
        Cursor::After(from) => {
            require_boundary(&mut file, length, from)?;
            let (end, exhausted) = forward(
                &mut file,
                length,
                from,
                budget,
                max_record,
                &mut |_, line| select(line),
            )?;
            Page {
                records: Vec::new(),
                scan_start: from,
                scan_end: end,
                store_end: length,
                limited: false,
                exhausted,
            }
        }
        Cursor::Tail | Cursor::Before(_) => {
            let to = match cursor {
                Cursor::Before(to) => {
                    require_boundary(&mut file, length, to)?;
                    to
                }
                _ => last_boundary(&mut file, length)?,
            };
            let (start, exhausted) = backward(&mut file, to, budget, max_record, &mut select)?;
            Page {
                records: Vec::new(),
                scan_start: start,
                scan_end: to,
                store_end: length,
                limited: false,
                exhausted,
            }
        }
    };
    if matches!(cursor, Cursor::Tail | Cursor::Before(_)) {
        records.reverse();
    }
    Ok(Page {
        records,
        limited,
        ..page
    })
}

fn cursor_error() -> Error {
    Error::bad(
        "The cursor is not a record boundary in this evidence store. Start again without a cursor.",
    )
}

fn require_boundary(file: &mut File, length: u64, offset: u64) -> Result<()> {
    if is_boundary(file, length, offset)? {
        Ok(())
    } else {
        Err(cursor_error())
    }
}

/// Reads the next bytes of a file that had them when its length was read. A
/// store only grows until it is cleared, so one that ends before is another.
fn fill(file: &mut File, buffer: &mut [u8]) -> Result<()> {
    file.read_exact(buffer).map_err(|error| match error.kind() {
        ErrorKind::UnexpectedEof => store_changed(),
        _ => error.into(),
    })
}

/// Whether a record can start at `offset`.
pub(super) fn is_boundary(file: &mut File, length: u64, offset: u64) -> Result<bool> {
    if offset > length {
        return Ok(false);
    }
    if offset == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::Start(offset - 1))?;
    let mut byte = [0];
    fill(file, &mut byte)?;
    Ok(byte[0] == b'\n')
}

/// The position after the last newline. A trailing record without one is
/// still being written and is left for a later read.
/// It reads back a chunk at a time, so a record bound far above the usual
/// record does not make every tail read that large.
pub(super) fn last_boundary(file: &mut File, length: u64) -> Result<u64> {
    let mut chunk = vec![0; CHUNK];
    let mut end = length;
    while end > 0 {
        let size = end.min(CHUNK as u64) as usize;
        let start = end - size as u64;
        file.seek(SeekFrom::Start(start))?;
        fill(file, &mut chunk[..size])?;
        if let Some(index) = chunk[..size].iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + index as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

/// Hands one line to `visit`: nothing of a blank one, and of one longer than
/// `max_record` only as much as shows that it is.
fn visit_line(
    line: &[u8],
    max_record: usize,
    visit: &mut impl FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    if line.len() > max_record {
        return visit(&line[..=max_record]);
    }
    Ok(line.iter().all(u8::is_ascii_whitespace) || visit(line)?)
}

/// Visits complete records in `[from, from + budget)` in file order, each with
/// where it starts. Returns the end of the last record read and whether the
/// budget stopped it. A line longer than `max_record` is read to its end
/// whatever the budget: a page that stopped inside it could not say where the
/// next one starts.
pub(super) fn forward(
    file: &mut File,
    length: u64,
    from: u64,
    budget: u64,
    max_record: usize,
    visit: &mut impl FnMut(u64, &[u8]) -> Result<bool>,
) -> Result<(u64, bool)> {
    let budget_end = length.min(from.saturating_add(budget));
    // `buffer` holds the bytes before `read` that belong to no visited line.
    let mut position = from;
    let mut read = from;
    let mut buffer = Vec::new();
    // The first bytes of a line already too long, whose end is not read yet.
    let mut long_line: Option<Vec<u8>> = None;
    file.seek(SeekFrom::Start(from))?;
    loop {
        let mut consumed = 0;
        while let Some(newline) = buffer[consumed..].iter().position(|byte| *byte == b'\n') {
            let end = consumed + newline;
            // The end of a line too long is looked for past the budget, and the
            // lines read with it are for a later read.
            if long_line.is_none() && position + (newline as u64) >= budget_end {
                return Ok((position, true));
            }
            let mut here = |line: &[u8]| visit(position, line);
            let more = match long_line.take() {
                Some(prefix) => visit_line(&prefix, max_record, &mut here)?,
                None => visit_line(&buffer[consumed..end], max_record, &mut here)?,
            };
            consumed = end + 1;
            position = read - (buffer.len() - consumed) as u64;
            if !more {
                return Ok((position, false));
            }
        }
        buffer.drain(..consumed);
        if long_line.is_some() {
            buffer.clear();
        } else if buffer.len() > max_record {
            long_line = Some(std::mem::take(&mut buffer));
        }
        let limit = if long_line.is_some() {
            length
        } else {
            budget_end
        };
        if read >= limit {
            // At the end of the file, unterminated bytes are a record still
            // being written. Before it, the budget stopped the read.
            return Ok((position, limit < length));
        }
        let size = (limit - read).min(CHUNK as u64) as usize;
        let start = buffer.len();
        buffer.resize(start + size, 0);
        fill(file, &mut buffer[start..])?;
        read += size as u64;
    }
}

/// Visits complete records ending at or before `to`, newest first, while their
/// bytes fit in `budget`. Returns the start of the oldest record read and
/// whether the budget stopped it. `to` must be a record boundary. A line
/// longer than `max_record` that ends at `to` is read whatever the budget, so
/// that the next page starts before it.
fn backward(
    file: &mut File,
    to: u64,
    budget: u64,
    max_record: usize,
    visit: &mut impl FnMut(&[u8]) -> Result<bool>,
) -> Result<(u64, bool)> {
    // `buffer` holds the file bytes `[position, end)`; `end` is the boundary
    // after the next record to visit.
    let mut position = to;
    let mut end = to;
    let mut buffer: Vec<u8> = Vec::new();
    while end > 0 {
        // The byte before `end` is this record's newline once it is buffered.
        let body = (end - position) as usize;
        let found = if body == 0 {
            None
        } else {
            buffer[..body - 1].iter().rposition(|byte| *byte == b'\n')
        };
        let start = match found {
            Some(index) => position + index as u64 + 1,
            None if position == 0 => 0,
            None if body > max_record + 1 => {
                // Too long to be a record: only its first bytes are kept.
                position = last_boundary(file, position)?;
                buffer.resize(max_record + 1, 0);
                file.seek(SeekFrom::Start(position))?;
                fill(file, &mut buffer)?;
                position
            }
            None => {
                let size = position.min(CHUNK as u64) as usize;
                position -= size as u64;
                let mut chunk = vec![0; size];
                file.seek(SeekFrom::Start(position))?;
                fill(file, &mut chunk)?;
                chunk.extend_from_slice(&buffer);
                buffer = chunk;
                continue;
            }
        };
        let length = end - start - 1;
        let first_and_long = end == to && length > max_record as u64;
        if to - start > budget && !first_and_long {
            return Ok((end, true));
        }
        let from = (start - position) as usize;
        let line = &buffer[from..buffer.len().min(from + length as usize)];
        let more = visit_line(line, max_record, visit)?;
        end = start;
        buffer.truncate(from);
        if !more {
            break;
        }
    }
    Ok((end, false))
}
