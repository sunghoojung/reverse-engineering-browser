//! One page of complete, newline-terminated records read forward or
//! backward from a record-boundary cursor within a byte budget.
use super::Cursor;
use crate::{
    error::{Error, Result},
    evidence,
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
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
/// accounts for each record and returns it when the filter selects it.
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
            let (end, exhausted) =
                forward(&mut file, length, from, budget, max_record, &mut select)?;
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
                _ => last_boundary(&mut file, length, max_record)?,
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
    if offset > length {
        return Err(cursor_error());
    }
    if offset == 0 {
        return Ok(());
    }
    file.seek(SeekFrom::Start(offset - 1))?;
    let mut byte = [0];
    file.read_exact(&mut byte)?;
    if byte[0] != b'\n' {
        return Err(cursor_error());
    }
    Ok(())
}

/// The position after the last newline. A trailing record without one is
/// still being written and is left for a later read.
/// It reads back a chunk at a time, so a record bound far above the usual
/// record does not make every tail read that large.
pub(super) fn last_boundary(file: &mut File, length: u64, max_record: usize) -> Result<u64> {
    let floor = length.saturating_sub(max_record as u64 + 1);
    let mut chunk = vec![0; CHUNK];
    let mut end = length;
    while end > floor {
        let size = (end - floor).min(CHUNK as u64) as usize;
        let start = end - size as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk[..size])?;
        if let Some(index) = chunk[..size].iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + index as u64 + 1);
        }
        end = start;
    }
    if floor == 0 { Ok(0) } else { Err(oversized()) }
}

fn oversized() -> Error {
    Error::new(500, "The evidence store contains an oversized record")
}

fn whitespace(line: &[u8]) -> bool {
    line.iter().all(u8::is_ascii_whitespace)
}

/// Visits complete records in `[from, from + budget)` in file order. Returns
/// the end of the last record read and whether the budget stopped it.
fn forward(
    file: &mut File,
    length: u64,
    from: u64,
    budget: u64,
    max_record: usize,
    visit: &mut impl FnMut(&[u8]) -> Result<bool>,
) -> Result<(u64, bool)> {
    let limit = length.min(from.saturating_add(budget));
    let mut position = from;
    let mut read = from;
    let mut buffer = Vec::new();
    let mut consumed = 0usize;
    file.seek(SeekFrom::Start(from))?;
    loop {
        while let Some(newline) = buffer[consumed..].iter().position(|byte| *byte == b'\n') {
            let line = &buffer[consumed..consumed + newline];
            if line.len() > max_record {
                return Err(oversized());
            }
            let more = whitespace(line) || visit(line)?;
            position += newline as u64 + 1;
            consumed += newline + 1;
            if !more {
                return Ok((position, false));
            }
        }
        if buffer.len() - consumed > max_record {
            return Err(oversized());
        }
        if read >= limit {
            // At the end of the file, unterminated bytes are a record still
            // being written. Before it, the budget stopped the read.
            return Ok((position, limit < length));
        }
        buffer.drain(..consumed);
        consumed = 0;
        let size = (limit - read).min(CHUNK as u64) as usize;
        let start = buffer.len();
        buffer.resize(start + size, 0);
        file.read_exact(&mut buffer[start..])?;
        read += size as u64;
    }
}

/// Visits complete records ending at or before `to`, newest first, while their
/// bytes fit in `budget`. Returns the start of the oldest record read and
/// whether the budget stopped it. `to` must be a record boundary.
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
            None => {
                if body > max_record + 1 {
                    return Err(oversized());
                }
                let size = position.min(CHUNK as u64) as usize;
                position -= size as u64;
                let mut chunk = vec![0; size];
                file.seek(SeekFrom::Start(position))?;
                file.read_exact(&mut chunk)?;
                chunk.extend_from_slice(&buffer);
                buffer = chunk;
                continue;
            }
        };
        if to - start > budget {
            return Ok((end, true));
        }
        let from = (start - position) as usize;
        let line = &buffer[from..from + (end - start) as usize - 1];
        if line.len() > max_record {
            return Err(oversized());
        }
        let more = whitespace(line) || visit(line)?;
        end = start;
        buffer.truncate(from);
        if !more {
            break;
        }
    }
    Ok((end, false))
}
