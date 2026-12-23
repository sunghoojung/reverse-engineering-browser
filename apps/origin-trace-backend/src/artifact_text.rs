//! Paged text reads and search of retained artifacts, for clients allowed to
//! read captured content: `reb-api call`, the UI, and an MCP connection
//! admitted with `--allow-content` (`--permission full`).
//!
//! A page is bounded so its whole JSON document stays under the MCP inline
//! limit (128 KiB): the text costs at most `TEXT_BUDGET` bytes once JSON
//! escapes are counted, and `next_offset` continues the read. A search reads
//! every selected artifact whole, whatever its size, and pages its matches
//! the same way. Every page and every searched file is verified against its
//! manifest digest, as `get_artifact_content` is. Nothing here interprets the
//! bytes.
use crate::{
    artifact_query::ArtifactFilter,
    error::{Code, Error, Result, check_cancelled},
    evidence, lone_surrogates,
    request_headers::Credentials,
    result_cache::{Cache, kept},
    websocket::text,
};
use base64::Engine;
use regex::bytes::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    path::Path,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[cfg(test)]
mod tests;

/// Header blocks and cookie lists hold `Cookie`, `Set-Cookie`, `Authorization`
/// and cookie values, which `get_request_headers` and `get_request_cookies`
/// withhold by name unless the caller asks for them. Text pages and search
/// return them only on that same request, so below Full access, where
/// `reb-api mcp` never asks, those values stay withheld.
pub const WITHHELD_KINDS: [&str; 3] = ["request_headers", "response_headers", "cookie_list"];

fn withheld(artifact: &Value, credentials: Credentials) -> bool {
    credentials == Credentials::Withheld
        && artifact["kind"]
            .as_str()
            .is_some_and(|kind| WITHHELD_KINDS.contains(&kind))
}

/// The largest page in source bytes, before the escaped-size budget applies.
pub const UTF8_PAGE_BYTES: usize = 65_536;
/// Hex doubles each byte, so this keeps hex text at 64 KiB.
pub const HEX_PAGE_BYTES: usize = 32_768;
/// Base64 adds a third, so this keeps base64 text at 64 KiB.
pub const BASE64_PAGE_BYTES: usize = 49_152;
/// JSON bytes the `text` field may cost, escapes included. The rest of the
/// document is under 1 KiB, so a page always fits the 128 KiB inline limit.
pub const TEXT_BUDGET: usize = 98_304;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Hex,
    Base64,
}

impl Encoding {
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw.unwrap_or("utf-8") {
            "utf-8" => Ok(Self::Utf8),
            "hex" => Ok(Self::Hex),
            "base64" => Ok(Self::Base64),
            _ => Err(Error::bad("encoding must be utf-8, hex or base64")),
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Hex => "hex",
            Self::Base64 => "base64",
        }
    }
    pub fn page_bytes(self) -> usize {
        match self {
            Self::Utf8 => UTF8_PAGE_BYTES,
            Self::Hex => HEX_PAGE_BYTES,
            Self::Base64 => BASE64_PAGE_BYTES,
        }
    }
}

/// What a JSON string costs for this character, as serde_json writes it.
fn escaped_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        ch if (ch as u32) < 0x20 => 6,
        ch => ch.len_utf8(),
    }
}

/// Decodes UTF-8 from the start of `bytes` until `max_bytes` source bytes or
/// the escaped `budget` are used. A character that starts before `max_bytes`
/// is finished from the bytes after it. Invalid sequences become U+FFFD and are
/// counted. A lone surrogate's three-byte form (compiled script text keeps
/// each as V8 wrote it) is one U+FFFD, counted apart so it is not mistaken for
/// damage. An incomplete character at the end of `bytes`, a surrogate's form
/// among them, is left for the next page unless `at_end` says nothing
/// follows. A surrogate's form is a script's alone: in any other artifact (a
/// response body, say) the same bytes are invalid UTF-8 like any other, and are
/// counted as damage. Returns the text, the source bytes it covers, the
/// replacement count and the lone surrogate count.
fn decode_utf8(
    bytes: &[u8],
    max_bytes: usize,
    at_end: bool,
    budget: usize,
    script: bool,
) -> (String, usize, usize, usize) {
    let mut text = String::new();
    let mut used = 0usize;
    let mut cost = 0usize;
    let mut replacements = 0usize;
    let mut lone = 0usize;
    'outer: while used < bytes.len() && used < max_bytes {
        let rest = &bytes[used..];
        let (valid, invalid) = match std::str::from_utf8(rest) {
            Ok(valid) => (valid, None),
            Err(error) => (
                std::str::from_utf8(&rest[..error.valid_up_to()]).unwrap_or(""),
                Some(error.error_len()),
            ),
        };
        for ch in valid.chars() {
            let next = escaped_len(ch);
            if used >= max_bytes || cost + next > budget {
                break 'outer;
            }
            cost += next;
            text.push(ch);
            used += ch.len_utf8();
        }
        match invalid {
            None => break,
            Some(Some(length)) => {
                let tail = &bytes[used..];
                let surrogate = script && lone_surrogates::starts_with_surrogate(tail);
                if !surrogate
                    && !at_end
                    && tail.len() < 3
                    && script
                    && lone_surrogates::ends_in_partial_surrogate(tail)
                {
                    break;
                }
                if used >= max_bytes || cost + 3 > budget {
                    break;
                }
                cost += 3;
                text.push('\u{FFFD}');
                if surrogate {
                    lone += 1;
                    used += 3;
                } else {
                    replacements += 1;
                    used += length;
                }
            }
            Some(None) => {
                if at_end && used < max_bytes && cost + 3 <= budget {
                    text.push('\u{FFFD}');
                    replacements += 1;
                    used = bytes.len();
                }
                break;
            }
        }
    }
    (text, used, replacements, lone)
}

/// Whether the artifact is script text, the one kind that stores a lone
/// surrogate as its own three bytes (protocol/native-compiled-scripts-v3.md).
fn is_script(artifact: &Value) -> bool {
    artifact["kind"] == "javascript"
}

fn artifact_identity(artifact: &Value) -> Value {
    let mut identity = json!({
        "artifact_id": artifact["artifact_id"],
        "session_id": artifact["session_id"],
        "kind": artifact["kind"],
        "mime_type": artifact["mime_type"],
        "byte_size": artifact["byte_size"],
        "sha256": artifact["sha256"],
    });
    evidence::copy_completion(artifact, &mut identity);
    identity
}

/// Bytes as the text of one page.
pub(crate) struct Piece {
    /// Bytes skipped, since they end a character of the page before.
    pub(crate) start: usize,
    pub(crate) text: String,
    /// Bytes the text covers.
    pub(crate) used: usize,
    pub(crate) replacements: usize,
    lone: usize,
}

/// The text of `window`, which holds `length` bytes and, for UTF-8, up to three
/// more to finish its last character with. `inside` says that bytes come before
/// it, `at_end` that none follow.
pub(crate) fn piece(
    window: &[u8],
    inside: bool,
    length: usize,
    at_end: bool,
    encoding: Encoding,
    script: bool,
) -> Piece {
    let (mut start, mut replacements, mut lone) = (0usize, 0, 0);
    let (text, used) = match encoding {
        Encoding::Utf8 => {
            // A page that begins inside a character starts at the next one.
            while inside && start < 3 && window.get(start).is_some_and(|b| b & 0xC0 == 0x80) {
                start += 1;
            }
            let (text, used, replaced, surrogates) =
                decode_utf8(&window[start..], length, at_end, TEXT_BUDGET, script);
            (replacements, lone) = (replaced, surrogates);
            (text, used)
        }
        Encoding::Hex => (hex::encode(window), window.len()),
        Encoding::Base64 => (
            base64::engine::general_purpose::STANDARD.encode(window),
            window.len(),
        ),
    };
    Piece {
        start,
        text,
        used,
        replacements,
        lone,
    }
}

/// One page of `artifact` from `offset`, at most `length` source bytes.
pub fn page(
    root: &Path,
    artifact: &Value,
    offset: usize,
    length: usize,
    encoding: Encoding,
    credentials: Credentials,
) -> Result<Value> {
    let total = artifact["byte_size"]
        .as_u64()
        .ok_or_else(|| Error::new(500, "Artifact content byte size is invalid"))?
        as usize;
    if withheld(artifact, credentials) {
        return Err(Error::bad(
            "Header blocks and cookie lists are returned as text only with credential_values=1, which reb-api mcp passes only with --allow-content. Read them with get_request_headers or get_request_cookies, which withhold credential and cookie values otherwise.",
        ));
    }
    if offset > total {
        return Err(Error::bad("offset exceeds the artifact byte size"));
    }
    let length = length.clamp(1, encoding.page_bytes());
    // Three more bytes let a UTF-8 page finish the character it started.
    let lookahead = if encoding == Encoding::Utf8 { 3 } else { 0 };
    let window = evidence::verified_range(root, artifact, offset, length + lookahead)?;
    let Piece {
        start,
        text,
        used,
        replacements,
        lone,
    } = piece(
        &window,
        offset > 0,
        length,
        offset + window.len() >= total,
        encoding,
        is_script(artifact),
    );
    let actual = offset + start;
    let next = actual + used;
    let mut page = json!({
        "format": "reb-artifact-text-v1",
        "artifact": artifact_identity(artifact),
        "encoding": encoding.name(),
        "offset": actual,
        "length": used,
        "next_offset": if next < total { json!(next) } else { Value::Null },
        "complete": actual == 0 && next >= total,
        "replacements": replacements,
        "lone_surrogates": lone,
        "page_limit_bytes": encoding.page_bytes(),
        "text": text,
    });
    if lone > 0 {
        page["lone_surrogates_note"] = json!(lone_surrogates::NOTE);
    }
    Ok(page)
}

/// Matches one page may return. A page is a paging unit, not a cap on what
/// is searched: every match is counted and `next_offset` reaches each one.
pub const SEARCH_MAX_LIMIT: usize = 200;
/// Bytes of the same line kept on each side of a match.
const SNIPPET_BYTES: usize = 48;
/// Bytes of a long regular-expression match shown in `match`. `byte_length`
/// and `utf16_length` always give the whole match.
const MATCH_TEXT_BYTES: usize = 256;
/// Artifacts named in each coverage list; the counts beside them are exact.
const LISTED: usize = 32;
/// Counted results kept, so the next page of a search counts nothing again.
const CACHED_SEARCHES: usize = 8;
/// Artifact bytes the counting workers hold at once. A larger file is read
/// alone, so every file is searched; this only stops several large files
/// from being held at the same time.
const IN_FLIGHT_BYTES: u64 = 256 * 1024 * 1024;
/// Matches between polls of the request, so an abandoned search stops.
const POLL_MATCHES: u64 = 65_536;
const WHAT: &str = "Artifact search";

pub struct SearchRequest {
    /// `q` as given: literal text, or a regular expression when `regex` is set.
    pub text: String,
    pub regex: bool,
    pub match_case: bool,
    pub filter: ArtifactFilter,
    pub offset: u64,
    pub limit: usize,
    pub credentials: Credentials,
}

impl SearchRequest {
    /// One line of text. Captured text is adversarial, so a regular
    /// expression runs on the `regex` crate, whose matching time is linear in
    /// the text whatever the pattern: nothing can backtrack.
    pub fn query(raw: &str) -> Result<String> {
        if raw.is_empty() || raw.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return Err(Error::bad("q must be text on one line"));
        }
        Ok(raw.to_owned())
    }

    /// Literal text matches itself only. Without `match_case`, letters fold
    /// by Unicode simple case folding, as Find in Sources folds them.
    fn pattern(&self) -> Result<Regex> {
        let source = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };
        RegexBuilder::new(&source)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .build()
            .map_err(|error| Error::bad(format!("q is not a valid regular expression: {error}")))
    }
}

/// Every nonempty match of `pattern` in `bytes`, left to right. An empty match
/// (a pattern such as `a*` between two letters) is not a match here, so no
/// pattern can report one match per byte. Polls the request between matches.
fn matches<'a>(
    pattern: &'a Regex,
    bytes: &'a [u8],
    cancelled: &'a AtomicBool,
) -> impl Iterator<Item = Result<regex::bytes::Match<'a>>> + 'a {
    let mut seen = 0u64;
    pattern
        .find_iter(bytes)
        .filter(|found| !found.is_empty())
        .map(move |found| {
            seen += 1;
            if seen.is_multiple_of(POLL_MATCHES) {
                check_cancelled(cancelled, WHAT)?;
            }
            Ok(found)
        })
}

/// What `bytes` decode to as the UI decodes them (each maximal invalid
/// sequence is one U+FFFD): characters and UTF-16 code units.
fn measure(bytes: &[u8]) -> (u64, u64) {
    let (mut chars, mut units) = (0u64, 0u64);
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            chars += 1;
            units += ch.len_utf16() as u64;
        }
        if !chunk.invalid().is_empty() {
            chars += 1;
            units += 1;
        }
    }
    (chars, units)
}

/// The line and columns of successive match starts in one file. Each call
/// continues from the previous position, so a page of matches on one long
/// minified line walks that line once.
#[derive(Default)]
struct Position {
    byte: usize,
    /// Lines before `byte`, 0-based.
    line: u64,
    line_start: usize,
    /// Characters and UTF-16 units from `line_start` to `byte`.
    chars: u64,
    units: u64,
}

impl Position {
    fn advance(&mut self, bytes: &[u8], to: usize) {
        let step = &bytes[self.byte..to];
        let breaks = step.iter().filter(|byte| **byte == b'\n').count() as u64;
        if breaks > 0 {
            self.line += breaks;
            self.line_start =
                self.byte + step.iter().rposition(|byte| *byte == b'\n').unwrap_or(0) + 1;
            (self.chars, self.units) = measure(&bytes[self.line_start..to]);
        } else {
            let (chars, units) = measure(step);
            self.chars += chars;
            self.units += units;
        }
        self.byte = to;
    }
}

/// Lossy text of `bytes`. A character cut at either end is dropped rather
/// than shown as U+FFFD.
fn lossy(bytes: &[u8]) -> String {
    let mut start = 0;
    while start < bytes.len().min(3) && bytes[start] & 0xC0 == 0x80 {
        start += 1;
    }
    let mut end = bytes.len();
    for back in 1..=3.min(end - start) {
        let byte = bytes[end - back];
        if byte & 0xC0 == 0x80 {
            continue;
        }
        let width = match byte {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        if width > back {
            end -= back;
        }
        break;
    }
    String::from_utf8_lossy(&bytes[start..end]).into_owned()
}

/// Matches in each selected artifact, from one count of every file.
struct Tally {
    /// Matches before each selected artifact.
    starts: Vec<u64>,
    total: u64,
    files_with_matches: usize,
    /// Indexes of artifacts that could not be read or verified.
    unreadable: Vec<usize>,
    /// Indexes of artifacts whose bytes are not valid UTF-8.
    not_utf8: Vec<usize>,
    /// Lone surrogates in each selected artifact, matched as U+FFFD.
    lone: Vec<u64>,
    bytes: u64,
}

/// Holds artifact bytes in flight to `IN_FLIGHT_BYTES`, waiting while it is
/// spent; one file always proceeds, whatever its size.
struct Budget {
    held: Mutex<u64>,
    freed: Condvar,
}

struct Held<'a>(&'a Budget, u64);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Ok(mut held) = self.0.held.lock() {
            *held -= self.1;
        }
        self.0.freed.notify_all();
    }
}

impl Budget {
    fn take(&self, size: u64, cancelled: &AtomicBool) -> Result<Held<'_>> {
        let poisoned = || Error::new(500, "Artifact search worker failed");
        let mut held = self.held.lock().map_err(|_| poisoned())?;
        while *held > 0 && *held + size > IN_FLIGHT_BYTES {
            held = self
                .freed
                .wait_timeout(held, Duration::from_millis(50))
                .map_err(|_| poisoned())?
                .0;
            check_cancelled(cancelled, WHAT)?;
        }
        *held += size;
        Ok(Held(self, size))
    }
}

/// One file's verified bytes, or None when it cannot be read or verified.
fn verified(root: &Path, artifact: &Value, cancelled: &AtomicBool) -> Result<Option<Vec<u8>>> {
    match evidence::verified_range_cancellable(root, artifact, 0, usize::MAX, cancelled) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.status == 499 => Err(error),
        Err(_) => Ok(None),
    }
}

/// One text a search reads: a whole file, or a message in a WebSocket log.
enum Searched<'a> {
    File(Cow<'a, [u8]>),
    Message(text::Text<'a>),
}

impl Searched<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::File(bytes) => bytes,
            Self::Message(text) => &text.bytes,
        }
    }
}

/// The texts of one file, and how many lone surrogates they show. Each message
/// of a WebSocket log is one, so that no match reads the heads between them.
fn searched<'a>(
    artifact: &Value,
    bytes: &'a [u8],
) -> (Box<dyn Iterator<Item = Searched<'a>> + 'a>, u64) {
    if artifact["kind"] == text::KIND
        && let Some(texts) = text::texts(bytes)
    {
        return (Box::new(texts.map(Searched::Message)), 0);
    }
    // A lone surrogate matches as the U+FFFD it is shown as; the swap keeps
    // every offset.
    let (shown, lone) = if is_script(artifact) {
        lone_surrogates::display(bytes)
    } else {
        (Cow::Borrowed(bytes), 0)
    };
    (Box::new(std::iter::once(Searched::File(shown))), lone)
}

/// Counts every match in every selected artifact on every core. Each worker
/// takes the next file; the first error, a cancelled request among them,
/// stops every worker.
fn tally(
    root: &Path,
    selected: &[Value],
    pattern: &Regex,
    cancelled: &AtomicBool,
) -> Result<Tally> {
    // (matches, readable, valid UTF-8, bytes, lone surrogates) per selected
    // artifact.
    let counts = Mutex::new(vec![(0u64, false, true, 0u64, 0u64); selected.len()]);
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let budget = Budget {
        held: Mutex::new(0),
        freed: Condvar::new(),
    };
    let count_files = || -> Result<()> {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= selected.len() || failed.load(Ordering::Relaxed) {
                return Ok(());
            }
            let work = || -> Result<(u64, bool, bool, u64, u64)> {
                let size = selected[index]["byte_size"].as_u64().unwrap_or(0);
                let _held = budget.take(size, cancelled)?;
                let Some(bytes) = verified(root, &selected[index], cancelled)? else {
                    return Ok((0, false, true, 0, 0));
                };
                let (texts, lone) = searched(&selected[index], &bytes);
                let mut found = 0u64;
                let mut utf8 = None;
                for text in texts {
                    if let Searched::Message(text) = &text {
                        utf8 =
                            Some(utf8 != Some(false) && std::str::from_utf8(&text.bytes).is_ok());
                    }
                    for item in matches(pattern, text.bytes(), cancelled) {
                        item?;
                        found += 1;
                    }
                }
                Ok((
                    found,
                    true,
                    utf8.unwrap_or_else(|| std::str::from_utf8(&bytes).is_ok()),
                    bytes.len() as u64,
                    lone,
                ))
            };
            match work() {
                Ok(count) => {
                    if let Ok(mut counts) = counts.lock() {
                        counts[index] = count;
                    }
                }
                Err(error) => {
                    failed.store(true, Ordering::Relaxed);
                    return Err(error);
                }
            }
        }
    };
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, selected.len().max(1));
    thread::scope(|scope| {
        let others: Vec<_> = (1..workers).map(|_| scope.spawn(count_files)).collect();
        let mut results = vec![count_files()];
        results.extend(others.into_iter().map(|worker| {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        }));
        results.into_iter().collect::<Result<Vec<()>>>()
    })?;
    let counts = counts
        .into_inner()
        .map_err(|_| Error::new(500, "Artifact search worker failed"))?;
    let mut tally = Tally {
        starts: Vec::with_capacity(counts.len()),
        total: 0,
        files_with_matches: 0,
        unreadable: Vec::new(),
        not_utf8: Vec::new(),
        lone: Vec::with_capacity(counts.len()),
        bytes: 0,
    };
    for (index, (found, readable, utf8, bytes, lone)) in counts.into_iter().enumerate() {
        tally.starts.push(tally.total);
        tally.lone.push(lone);
        tally.total += found;
        tally.files_with_matches += usize::from(found > 0);
        tally.bytes += bytes;
        if !readable {
            tally.unreadable.push(index);
        } else if !utf8 {
            tally.not_utf8.push(index);
        }
    }
    Ok(tally)
}

/// One match as a result row: its byte range, its line and its columns in
/// characters and in UTF-16 units, and context from the same line.
fn match_row(artifact: &Value, bytes: &[u8], at: &Position, start: usize, end: usize) -> Value {
    let before_start = start.saturating_sub(SNIPPET_BYTES).max(at.line_start);
    let window = &bytes[end..bytes.len().min(end + SNIPPET_BYTES)];
    let after_end = window
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(end + window.len(), |line_end| end + line_end);
    let shown = end.min(start + MATCH_TEXT_BYTES);
    json!({
        "artifact_id": artifact["artifact_id"],
        "session_id": artifact["session_id"],
        "kind": artifact["kind"],
        "byte_offset": start,
        "byte_length": end - start,
        "line": at.line + 1,
        "column": at.chars + 1,
        "utf16_column": at.units + 1,
        "utf16_length": measure(&bytes[start..end]).1,
        "before": lossy(&bytes[before_start..start]).trim_start(),
        "match": if shown < end { lossy(&bytes[start..shown]) } else { String::from_utf8_lossy(&bytes[start..end]).into_owned() },
        "match_complete": shown == end,
        "after": lossy(&bytes[end..after_end]).trim_end(),
        "clipped_before": before_start > at.line_start,
        "clipped_after": after_end == end + SNIPPET_BYTES && after_end < bytes.len(),
    })
}

/// Every match in the selected artifacts, oldest artifact first, counted
/// exactly and returned a page at a time. Each artifact is searched whole,
/// whatever its size, and verified against its manifest digest. The count is
/// kept for the query and artifact set, so a later page reads only the files
/// whose matches it lists.
pub fn search(root: &Path, request: &SearchRequest, cancelled: &AtomicBool) -> Result<Value> {
    type Key = (String, bool, bool, Vec<(String, String)>);
    static SEARCHES: Cache<Key, Tally> = Mutex::new(Vec::new());
    let pattern = request.pattern()?;
    // Header blocks and cookie lists are searched only when credential
    // values were asked for, so no other match can show one.
    let selected = evidence::select_artifacts(root, |artifact| {
        !withheld(artifact, request.credentials)
            && request.filter.matches(&evidence::public_artifact(artifact))
    })?;
    let set = selected
        .iter()
        .map(|artifact| {
            (
                artifact["artifact_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                artifact["sha256"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let key = (request.text.clone(), request.regex, request.match_case, set);
    let tally = kept(&SEARCHES, key, CACHED_SEARCHES, || {
        tally(root, &selected, &pattern, cancelled)
    })?;
    let mut rows = Vec::new();
    let mut files = Vec::new();
    let first = tally
        .starts
        .partition_point(|start| *start <= request.offset)
        .saturating_sub(1);
    for (index, (artifact, start)) in selected.iter().zip(&tally.starts).enumerate().skip(first) {
        let start = *start;
        let end = tally.starts.get(index + 1).copied().unwrap_or(tally.total);
        if rows.len() >= request.limit || start >= tally.total {
            break;
        }
        // A file without a match on this page is never read again.
        if end == start || end <= request.offset {
            continue;
        }
        let stored = verified(root, artifact, cancelled)?.ok_or_else(|| {
            Error::new(500, "Artifact changed during the search; search again")
                .with_code(Code::ArtifactIntegrity)
        })?;
        let mut file = json!({
            "artifact_id": artifact["artifact_id"],
            "matches": end - start,
            "first_match": start,
            "valid_utf8": tally.not_utf8.binary_search(&index).is_err(),
            "lone_surrogates": tally.lone[index],
        });
        evidence::copy_completion(artifact, &mut file);
        files.push(file);
        let mut rank = start;
        'file: for text in searched(artifact, &stored).0 {
            let bytes = text.bytes();
            let mut at = Position::default();
            for found in matches(&pattern, bytes, cancelled) {
                let found = found?;
                rank += 1;
                if rank <= request.offset {
                    continue;
                }
                at.advance(bytes, found.start());
                let mut row = match_row(artifact, bytes, &at, found.start(), found.end());
                if let Searched::Message(text) = &text {
                    row["byte_offset"] = json!(text.place(found.start()));
                    row["websocket"] = text.named(found.start());
                }
                rows.push(row);
                if rows.len() >= request.limit {
                    break 'file;
                }
            }
        }
    }
    let next = request.offset + rows.len() as u64;
    let listed = |indexes: &[usize], reason: Option<&str>| {
        indexes
            .iter()
            .take(LISTED)
            .map(|index| match reason {
                Some(reason) => {
                    json!({"artifact_id": selected[*index]["artifact_id"], "reason": reason})
                }
                None => selected[*index]["artifact_id"].clone(),
            })
            .collect::<Vec<_>>()
    };
    let with_lone: Vec<usize> = (0..selected.len())
        .filter(|index| tally.lone[*index] > 0)
        .collect();
    let mut result = json!({
        "format": "reb-artifact-search-v2",
        "query": {
            "q_bytes": request.text.len(),
            "regex": request.regex,
            "match_case": request.match_case,
            "filters": request.filter.echo(),
            "offset": request.offset,
            "limit": request.limit,
        },
        "total_matches": tally.total,
        "files_with_matches": tally.files_with_matches,
        "matches": rows,
        "files": files,
        "next_offset": if next < tally.total { json!(next) } else { Value::Null },
        "coverage": {
            "artifacts_selected": selected.len(),
            "artifacts_searched": selected.len() - tally.unreadable.len(),
            "bytes_searched": tally.bytes,
            "not_searched": listed(&tally.unreadable, Some("unreadable_or_integrity")),
            "not_searched_count": tally.unreadable.len(),
            "not_valid_utf8": listed(&tally.not_utf8, None),
            "not_valid_utf8_count": tally.not_utf8.len(),
            "with_lone_surrogates": listed(&with_lone, None),
            "with_lone_surrogates_count": with_lone.len(),
            "complete": tally.unreadable.is_empty(),
        },
    });
    if !with_lone.is_empty() {
        result["coverage"]["lone_surrogates_note"] = json!(lone_surrogates::NOTE);
    }
    Ok(result)
}
