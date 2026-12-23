//! What a replay read at each pause of its recipe: `values.jsonl` in the folder
//! of a replay ([`docs/product/replay-tool-v1.md`](../../../../docs/product/replay-tool-v1.md)).
//! This is the one reader of that file here. A row's place in the stream becomes
//! a step in `at_step`.
//!
//! A value is handed on as the text the replay wrote. The file is almost JSON:
//! `undefined`, `NaN` and `-0` stand in it as they are, and a text that starts
//! with `<` is a remark of the program (`"<no such name here>"`). Parsed, some of
//! them would be refused and others could not be told from a value of the page.
use super::error::{Reason, Result, StreamError};
use serde::Serialize;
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
/// The files that say what the replay was asked for and what it found.
const MOST_REPORT: u64 = 64 << 20;
/// A row above this is answered with its size and without its values: the
/// replay writes up to 1 GiB, and one row could be all of it.
const MOST_ROW: u64 = 16 << 20;
/// The page ends after the row that passes it, so it has one row at least.
const PAGE_BYTES: u64 = 1 << 20;
const VALUES: &[u8] = b"\"values\":[";

/// A place of the recipe, in the order the rows number them.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Site {
    pub site: u32,
    /// `js` or `wasm`.
    pub kind: &'static str,
    /// The script, by the digest of its UTF-16 units, or the Wasm module, by
    /// that of its bytes.
    pub sha256: Option<String>,
    /// The offset the recipe names: UTF-16 units into the script, or bytes into
    /// the module.
    pub offset: Option<u64>,
    /// Where the replay paused for it: the last place at or before that offset
    /// where V8 can. `None` when it was not found, so nothing was read there.
    pub paused_at: Option<u64>,
    /// How often it paused there.
    pub pauses: u64,
    /// How often a site that follows its dispatcher paused: that is in
    /// `states.bin` and has no rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followed: Option<u64>,
    pub problem: Option<String>,
    /// What each value of a row is, in their order.
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Row {
    pub site: u32,
    /// Which pause of that site this is, from 0.
    pub pause: u64,
    /// The step of the replay's stream that was about to run, as the other
    /// reads count them. `None` when it was not found or the index is not there.
    pub step: Option<u64>,
    pub word: u64,
    pub bits: u32,
    /// Each value as the replay wrote it. `None` for a row too large to hand on.
    pub values: Option<Vec<String>>,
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
    len: u64,
    pub sites: Vec<Site>,
    pub rows: u64,
    /// The replay stopped to write rows at its limit of 1 GiB.
    pub file_is_truncated: bool,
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

fn report(folder: &Path, name: &str) -> Result<Value> {
    let damaged = |why: String| StreamError::new(Reason::Container, format!("{name}: {why}"));
    let file = open_file(&folder.join(name)).map_err(|error| damaged(error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MOST_REPORT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_REPORT {
        return Err(damaged(format!("it is larger than {MOST_REPORT} bytes")));
    }
    serde_json::from_slice(&bytes).map_err(|error| damaged(error.to_string()))
}

/// What a site reads, in the order of its values. A Wasm site always reads the
/// place in the guest program and the opcode there first.
fn names_of(wasm: bool, asked: &Value) -> Vec<String> {
    let list = |key: &str| asked[key].as_array().into_iter().flatten();
    if !wasm {
        return list("names")
            .map(|name| name.as_str().unwrap_or_default().to_owned())
            .collect();
    }
    let mut names = vec!["position".to_owned(), "opcode".to_owned()];
    names.extend(list("locals").map(|index| format!("local {}", plain(index))));
    names.extend(list("memory").map(|range| {
        let base = &range["base"];
        let from = match base["kind"].as_str() {
            Some("constant") => plain(&base["value"]),
            Some("local") => format!("local {}", plain(&base["local_index"])),
            _ => format!(
                "the address followed from local {}",
                plain(&base["local_index"])
            ),
        };
        let moved = match plain(&range["adjustment"]) {
            zero if zero == "0" => String::new(),
            back if back.starts_with('-') => format!(" - {}", &back[1..]),
            on => format!(" + {on}"),
        };
        format!(
            "{} bytes of memory {} at {from}{moved}",
            plain(&range["length"]),
            plain(&range["memory_index"]),
        )
    }));
    names
}

/// A number, which a recipe may write as a text.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "0".into(),
        other => other.to_string(),
    }
}

fn sites_of(recipe: &Value, found: &Value) -> Vec<Site> {
    let mut sites = Vec::new();
    for (wasm, list) in [(false, &recipe["javascript"]), (true, &recipe["wasm"])] {
        for asked in list.as_array().into_iter().flatten() {
            let what = &found["sites"][sites.len()];
            let (digest, offset) = if wasm {
                (
                    &asked["module_sha256"],
                    &asked["site"]["dispatch_module_offset"],
                )
            } else {
                (
                    &asked["site"]["source_sha256"],
                    &asked["site"]["anchor_offset"],
                )
            };
            let follows = matches!(asked["follow"], Value::Bool(true) | Value::Object(_));
            sites.push(Site {
                site: sites.len() as u32,
                kind: if wasm { "wasm" } else { "js" },
                sha256: digest.as_str().map(str::to_owned),
                offset: offset.as_u64(),
                paused_at: what["offset"].as_u64().filter(|_| what["found"] == true),
                pauses: what["states"].as_u64().unwrap_or(0),
                followed: what["followed"].as_u64(),
                problem: what["problem"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                names: if follows {
                    Vec::new()
                } else {
                    names_of(wasm, asked)
                },
            });
        }
    }
    sites
}

impl Values {
    /// The values a replay read, `None` when it was run without a recipe.
    pub fn open(folder: &Path) -> Result<Option<Self>> {
        let file = match open_file(&folder.join(FILE)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other
                .map_err(|error| StreamError::new(Reason::Container, format!("{FILE}: {error}")))?,
        };
        let found = report(folder, "replay.json")?["values"].take();
        Ok(Some(Self {
            len: file.metadata()?.len(),
            sites: sites_of(&report(folder, "input-values.json")?, &found),
            rows: found["states"].as_u64().unwrap_or(0),
            file_is_truncated: found["file_is_truncated"] == true,
            file,
        }))
    }

    fn damaged(at: u64, why: &str) -> StreamError {
        StreamError::new(
            Reason::Container,
            format!("{FILE}: the row at byte {at} {why}"),
        )
    }

    /// Whether a row starts at this byte, as every `next` of a page does.
    pub fn is_a_start(&mut self, at: u64) -> Result<bool> {
        if at == 0 || at > self.len {
            return Ok(at == 0);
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
        let (mut low, mut high) = (0, self.len);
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
        while at < self.len && rows.len() < limit && bytes < PAGE_BYTES {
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
            next: (at < self.len).then_some(at),
        })
    }
}

fn read_row(reader: &mut impl BufRead, start: u64) -> Result<Row> {
    let mut line = Vec::new();
    let mut size = reader.take(MOST_ROW).read_until(b'\n', &mut line)? as u64;
    let whole = line.last() == Some(&b'\n');
    if !whole {
        // Only its beginning is kept: the place, and that there is more.
        size += reader.skip_until(b'\n')? as u64;
    }
    let end = start + size;
    let damaged = |why: &str| Values::damaged(start, why);
    if !whole && size < MOST_ROW {
        return Err(damaged("does not end"));
    }
    let list = line
        .windows(VALUES.len())
        .position(|bytes| bytes == VALUES)
        .ok_or_else(|| damaged("holds no values"))?;
    let mut head = line[..list].to_vec();
    while head
        .last()
        .is_some_and(|b| *b == b',' || b.is_ascii_whitespace())
    {
        head.pop();
    }
    head.push(b'}');
    let head: Value = serde_json::from_slice(&head).map_err(|error| damaged(&error.to_string()))?;
    let number = |key: &str| {
        head[key]
            .as_u64()
            .ok_or_else(|| damaged(&format!("has no {key}")))
    };
    let small = |key: &str| {
        number(key)
            .and_then(|n| u32::try_from(n).map_err(|_| damaged(&format!("has a wrong {key}"))))
    };
    let values = if whole {
        Some(
            split(&line[list + VALUES.len()..])
                .ok_or_else(|| damaged("holds values that do not end"))?,
        )
    } else {
        None
    };
    Ok(Row {
        site: small("site")?,
        pause: number("step")?,
        step: None,
        word: number("word")?,
        bits: small("bits")?,
        values_bytes: values
            .is_none()
            .then_some(size - (list + VALUES.len()) as u64),
        values,
        start,
        end,
    })
}

/// The items of a list, each as it is written, up to the bracket that closes it.
fn split(list: &[u8]) -> Option<Vec<String>> {
    let (mut items, mut from, mut depth, mut quoted) = (Vec::new(), 0, 0u32, false);
    let mut at = 0;
    while at < list.len() {
        let byte = list[at];
        match byte {
            b'\\' if quoted => at += 1,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'[' | b'{' => depth += 1,
            b']' if depth == 0 => {
                if from < at || !items.is_empty() {
                    items.push(text_of(&list[from..at]));
                }
                return Some(items);
            }
            b']' | b'}' => depth = depth.checked_sub(1)?,
            b',' if depth == 0 => {
                items.push(text_of(&list[from..at]));
                from = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The text of a value. A surrogate that stands alone has its three bytes in the
/// file, which no text can hold: it is written as the escape it has in JSON.
fn text_of(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut rest = bytes;
    loop {
        let valid = match std::str::from_utf8(rest) {
            Ok(all) => return text + all,
            Err(error) => error.valid_up_to(),
        };
        text += &String::from_utf8_lossy(&rest[..valid]);
        rest = &rest[valid..];
        rest = match rest {
            [0xed, high @ 0xa0..=0xbf, low @ 0x80..=0xbf, after @ ..] => {
                let unit = 0xd000 | u32::from(high & 0x3f) << 6 | u32::from(low & 0x3f);
                text += &format!("\\u{unit:04x}");
                after
            }
            _ => {
                text.push(char::REPLACEMENT_CHARACTER);
                &rest[1..]
            }
        };
    }
}

#[cfg(test)]
pub(crate) mod tests;
