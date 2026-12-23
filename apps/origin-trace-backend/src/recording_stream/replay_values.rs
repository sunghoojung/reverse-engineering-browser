//! What a replay read at each pause of its recipe: `values.jsonl` in the folder
//! of a replay ([`docs/product/replay-tool-v1.md`](../../../../docs/product/replay-tool-v1.md),
//! "The lines"). This is the one reader of that file here. A row's place in the
//! stream becomes a step in `at_step`.
//!
//! The file is JSON, one object to a line: what the replay was asked for, then a
//! row for each pause, and behind them why there are no more, where some are
//! missing. A value is handed on as the JSON it is.
use super::error::{Reason, Result, StreamError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::Instant,
};

mod at_step;

const FILE: &str = "values.jsonl";
/// The one form of the file that is read here.
pub const SCHEMA: &str = "reb-replayed-values-v1";
/// The first line holds the recipe's names, and a recipe is no larger.
const MOST_HEAD: u64 = 64 << 20;
/// A row above this is answered with its size and without its values: the
/// replay writes up to 1 GiB, and one row could be all of it.
const MOST_ROW: u64 = 16 << 20;
/// The last line is a sentence and a number.
const MOST_CUT: u64 = 64 << 10;
/// The page ends after the row that passes it, so it has one row at least.
const PAGE_BYTES: u64 = 1 << 20;
const VALUES: &[u8] = b", \"values\": [";

/// A place of the recipe, as the first line tells of it. What the replay did not
/// say, because it was stopped, is `None`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Site {
    pub site: u32,
    pub language: Language,
    /// The script, by the digest of its UTF-16 units, or the Wasm module, by
    /// that of its bytes.
    pub sha256: String,
    /// What each value of a row is, in their order. A name that is no text in
    /// JSON is an object, as a value is.
    pub names: Vec<Value>,
    /// It follows its dispatcher: what it read is in `states.bin` and has no rows.
    pub follow: bool,
    pub found: Option<bool>,
    /// How often the page compiled the script, or the module.
    pub copies: Option<u64>,
    /// The offset the recipe names: UTF-16 units into the script, or bytes into
    /// the module.
    pub asked: Option<i64>,
    /// Where the replay paused for it: the last place at or before that offset
    /// where V8 can.
    pub offset: Option<i64>,
    /// How often it paused there.
    pub states: Option<u64>,
    pub left_out: Option<u64>,
    pub problem: Option<Value>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    JavaScript,
    Wasm,
}

#[derive(Deserialize)]
struct Head {
    sites: Vec<Site>,
}

/// A row as it stands in the file.
#[derive(Deserialize)]
struct Line {
    site: u32,
    step: u64,
    word: u64,
    bits: u32,
    agreed: bool,
    values: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct Cut {
    cut: String,
    states: u64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Row {
    pub site: u32,
    /// The number of this state in `states.bin`, from 0. The file calls it
    /// `step`, which here is one of the stream.
    pub state: u64,
    /// The step of the replay's stream that was about to run, as the other
    /// reads count them. `None` when it was not found or the index is not there.
    pub step: Option<u64>,
    pub word: u64,
    pub bits: u32,
    /// Whether all that the replay and the recording wrote before it is the same.
    pub agreed: bool,
    /// `None` for a row too large to hand on.
    pub values: Option<Vec<Value>>,
    /// The size of what `values` would hold, when it is not there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_bytes: Option<u64>,
    /// Where its line starts in the file, and where the next one does.
    #[serde(skip)]
    pub start: u64,
    #[serde(skip)]
    end: u64,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub rows: Vec<Row>,
    /// Where the next page starts in the file.
    pub next: Option<u64>,
}

pub struct Values {
    file: File,
    /// Where the first row starts.
    pub first: u64,
    /// Behind the last row.
    end: u64,
    pub sites: Vec<Site>,
    /// The rows of the file. `None` when the replay did not say.
    pub rows: Option<u64>,
    /// Why the file does not hold every state.
    pub cut: Option<String>,
}

/// What the folder of a replay has.
pub enum Found {
    /// The replay was not asked to read any value by its name.
    Nothing,
    /// A file in another form than this reads.
    OtherForm,
    Values(Values),
}

fn open_file(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("it is no regular file"));
    }
    Ok(file)
}

fn damaged(what: impl std::fmt::Display) -> StreamError {
    StreamError::new(Reason::Container, format!("{FILE}: {what}"))
}

impl Values {
    /// The values a replay read.
    pub fn open(folder: &Path) -> Result<Found> {
        let mut file = match open_file(&folder.join(FILE)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Found::Nothing);
            }
            other => other.map_err(damaged)?,
        };
        let mut head = Vec::new();
        BufReader::new(&file)
            .take(MOST_HEAD)
            .read_until(b'\n', &mut head)?;
        // A file of another form can start with anything, so what is wrong with
        // its first line is no damage before the line says that it is of this one.
        let told: Value = serde_json::from_slice(&head).unwrap_or_default();
        if told["schema"] != SCHEMA {
            return Ok(Found::OtherForm);
        }
        let sites = Head::deserialize(told)
            .map_err(|error| damaged(format!("its first line: {error}")))?
            .sites;
        if (0..).zip(&sites).any(|(at, site)| site.site != at) {
            return Err(damaged(
                "its first line does not number the places in order",
            ));
        }
        let (first, len) = (head.len() as u64, file.metadata()?.len());
        let cut = cut_of(&mut file, first, len)?;
        Ok(Found::Values(Self {
            file,
            first,
            end: cut.as_ref().map_or(len, |(start, _)| *start),
            rows: match &cut {
                Some((_, cut)) => Some(cut.states),
                None => sites
                    .iter()
                    .filter(|site| !site.follow)
                    .map(|site| site.states)
                    .sum(),
            },
            sites,
            cut: cut.map(|(_, cut)| cut.cut),
        }))
    }

    /// Whether a row starts at this byte, as every `next` of a page does, or the
    /// last one ends there.
    pub fn is_a_start(&mut self, at: u64) -> Result<bool> {
        if at <= self.first || at > self.end {
            return Ok(at == self.first);
        }
        let mut before = [0];
        self.file.seek(SeekFrom::Start(at - 1))?;
        self.file.read_exact(&mut before)?;
        Ok(before[0] == b'\n')
    }

    /// The first row at or after a word. The rows are in the order of the run.
    pub fn row_at_word(&mut self, word: u64) -> Result<u64> {
        // `low` is the start of a row, and every row before it stands before the
        // word. No row that starts at `high` or later does.
        let (mut low, mut high) = (self.first, self.end);
        while low < high {
            let middle = low + (high - low) / 2;
            let start = self.start_after(middle, low)?;
            if start >= high {
                high = middle;
                continue;
            }
            let row = self.read_row(start)?;
            if row.word < word {
                low = row.end;
            } else {
                high = start;
            }
        }
        Ok(low)
    }

    /// The start of the first row at or after `at`. The one at `known`, which is
    /// no later, is a start.
    fn start_after(&mut self, at: u64, known: u64) -> Result<u64> {
        if at == known {
            return Ok(known);
        }
        self.file.seek(SeekFrom::Start(at - 1))?;
        let mut reader = BufReader::new(&self.file);
        Ok(at - 1 + reader.skip_until(b'\n')? as u64)
    }

    fn read_row(&mut self, start: u64) -> Result<Row> {
        self.file.seek(SeekFrom::Start(start))?;
        read_row(&mut BufReader::new(&self.file), start)
    }

    /// Rows from a byte of the file on, of every site or of one.
    pub fn page(
        &mut self,
        from: u64,
        site: Option<u32>,
        limit: usize,
        deadline: Instant,
    ) -> Result<Page> {
        self.file.seek(SeekFrom::Start(from))?;
        let mut reader = BufReader::with_capacity(1 << 16, &self.file);
        let (mut at, mut rows, mut bytes) = (from, Vec::new(), 0);
        while at < self.end && rows.len() < limit && bytes < PAGE_BYTES {
            // Rows of other sites are passed over until the time is up.
            if at > from && Instant::now() >= deadline {
                break;
            }
            let row = read_row(&mut reader, at)?;
            let size = row.end - at;
            at = row.end;
            if site.is_none_or(|site| site == row.site) {
                bytes += size;
                rows.push(row);
            }
        }
        Ok(Page {
            rows,
            next: (at < self.end).then_some(at),
        })
    }
}

/// The last line where it says that the file does not hold every state, and
/// where it starts.
fn cut_of(file: &mut File, first: u64, len: u64) -> Result<Option<(u64, Cut)>> {
    let from = len.saturating_sub(MOST_CUT).max(first);
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(from))?;
    file.take(len - from).read_to_end(&mut tail)?;
    let Some((b'\n', lines)) = tail.split_last() else {
        return Ok(None);
    };
    // One that starts before what was read is longer than such a line is.
    let start = match lines.iter().rposition(|byte| *byte == b'\n') {
        Some(before) => before + 1,
        None if from == first => 0,
        None => return Ok(None),
    };
    if !lines[start..].starts_with(b"{\"cut\"") {
        return Ok(None);
    }
    let cut = serde_json::from_slice(&lines[start..])
        .map_err(|error| damaged(format!("its last line: {error}")))?;
    Ok(Some((from + start as u64, cut)))
}

fn read_row(reader: &mut impl BufRead, start: u64) -> Result<Row> {
    let mut line = Vec::new();
    let mut size = reader.take(MOST_ROW).read_until(b'\n', &mut line)? as u64;
    let whole = line.last() == Some(&b'\n');
    let damaged = |why: &str| damaged(format!("the row at byte {start} {why}"));
    let mut values_bytes = None;
    if !whole {
        // Only its beginning is kept: the place, and that there is more.
        size += reader.skip_until(b'\n')? as u64;
        if size < MOST_ROW {
            return Err(damaged("does not end"));
        }
        let list = line
            .windows(VALUES.len())
            .position(|bytes| bytes == VALUES)
            .ok_or_else(|| damaged("holds no values"))?;
        values_bytes = Some(size - (list + VALUES.len()) as u64);
        line.truncate(list);
        line.push(b'}');
    }
    let told: Line =
        serde_json::from_slice(&line).map_err(|error| damaged(&format!("is no row: {error}")))?;
    if whole && told.values.is_none() {
        return Err(damaged("holds no values"));
    }
    Ok(Row {
        site: told.site,
        state: told.step,
        step: None,
        word: told.word,
        bits: told.bits,
        agreed: told.agreed,
        values: told.values,
        values_bytes,
        start,
        end: start + size,
    })
}

#[cfg(test)]
pub(crate) mod tests;
