//! The streams V8's cctests dump when `REB_JS_STREAM_DIR` is set, read back by
//! this reader and compared with what V8 itself wrote beside them:
//!
//! ```text
//! <dir>/<name>/streams/1/<n>.rebr   the stream, as the contract's chunk files
//! <dir>/<name>/marks.txt            what `mark()` was called with, one per line
//! <dir>/<name>/scripts/<id>.js      V8's own copy of each script's text
//! ```
//!
//! There is no manifest, so what the recorder would say about a stream (state,
//! chunk digests) is not judged. What is judged needs nothing but the folder:
//! every chunk header holds, the reader walks every stream to its last word
//! and finds `stream_end`, no `js_uncovered` stands in it, the text of each
//! script is byte for byte what V8 wrote, and the `mark(n)` calls the reader
//! reaches by replaying the stream's decisions over its own copy of the code
//! are the calls V8 made, in the same order. The marks come from the stream
//! alone: a call bytecode whose source position is a `mark(` followed by
//! digits and `)` in the script's text, counted in UTF-16 units, as V8's own
//! decoder in the cctests finds them.
//!
//! With `REB_JS_STREAM_DIR` set to the folder the cctests wrote, the last test
//! checks every case in it and fails on any difference:
//!
//! ```sh
//! REB_JS_STREAM_DIR=/path/to/dump cargo test --locked --lib \
//!   --manifest-path apps/origin-trace-backend/Cargo.toml \
//!   recording_stream::tests::js_folder -- --nocapture
//! ```
use crate::recording_stream::{
    code_cache::CodeCache,
    reader::StreamReader,
    registry::{blob_bytes, script_flag},
    source::Recording,
    walk::{Flow, Frame, FrameKind, Prog, Sink, Walker},
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The most bytes of one script's text this check reads from a stream.
const MAX_TEXT: u64 = 256 << 20;

/// What one case folder came to.
#[derive(Debug, Default)]
pub struct CaseReport {
    pub name: String,
    /// Every difference found, in the order it was found.
    pub problems: Vec<String>,
    pub streams: usize,
    pub words: u64,
    pub steps: u64,
    /// Light streams (versions 2 and 3): no steps, so no `mark()` to reach.
    pub light: usize,
    /// Of those, the ones that hold every input.
    pub light_held: usize,
    /// `mark()` calls the reader reached.
    pub marks: usize,
    /// `js_script` records in the stream.
    pub scripts: usize,
    /// Scripts whose text was compared with a file of V8's.
    pub compared: usize,
    /// Of those, scripts V8 wrote with each lone surrogate replaced.
    pub lossy: usize,
    /// Scripts the stream names and V8 left no file for (V8 had dropped them).
    pub without_file: usize,
    /// Files of V8's for a script no function of the stream ran from.
    pub unseen_files: usize,
}

/// The light cases that lose an input: a program that passes a value V8 does
/// not keep, an error whose text reads as the lines of frames, Wasm bytes that
/// came on a thread the recorder does not see, and memory that the page let go
/// of, or sent a part of, while the browser still holds it.
const LIGHT_CASES_WITH_A_MARK: [&str; 8] = [
    "host-inputs-Light-paths-1",
    "host-inputs-Light-Errors",
    "host-inputs-Light-WasmBytesOfAnotherThread",
    "host-inputs-Light-PageGrownHeld",
    "host-inputs-Light-PageGrownHeldAndRead",
    "host-inputs-Light-PageMemoryStillHeld",
    "host-inputs-Light-PageSentPartKept",
    "host-inputs-Light-PageSentPartKeptAgain",
];

/// The light cases that lost an input and may not have.
pub fn light_cases_without_every_input(cases: &[CaseReport]) -> Vec<&str> {
    cases
        .iter()
        .filter(|case| {
            case.light_held < case.light && !LIGHT_CASES_WITH_A_MARK.contains(&case.name.as_str())
        })
        .map(|case| case.name.as_str())
        .collect()
}

impl CaseReport {
    pub fn summary(&self) -> String {
        if self.light > 0 {
            return format!(
                "{}: light, {} words, {} scripts, inputs {}, {} problems",
                self.name,
                self.words,
                self.scripts,
                if self.light_held == self.light {
                    "held"
                } else {
                    "not all held"
                },
                self.problems.len()
            );
        }
        format!(
            "{}: {} streams, {} words, {} steps, {} marks, {} scripts ({} compared, {} lossy, \
             {} without a file, {} files for scripts the stream never named), {} problems",
            self.name,
            self.streams,
            self.words,
            self.steps,
            self.marks,
            self.scripts,
            self.compared,
            self.lossy,
            self.without_file,
            self.unseen_files,
            self.problems.len()
        )
    }
}

/// The case folders under `dir`, or `dir` itself when it holds the streams of
/// one case. Sorted by name.
pub fn case_folders(dir: &Path) -> Vec<PathBuf> {
    if dir.join("streams").is_dir() {
        return vec![dir.to_path_buf()];
    }
    let mut cases: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join("streams").is_dir())
                .collect()
        })
        .unwrap_or_default();
    cases.sort();
    cases
}

/// Checks every case under `dir`.
pub fn check_folder(dir: &Path) -> Vec<CaseReport> {
    case_folders(dir).iter().map(|c| check_case(c)).collect()
}

/// The numbers of the stream folders of one case, ascending.
fn stream_numbers(case: &Path) -> Vec<u64> {
    let mut numbers: Vec<u64> = fs::read_dir(case.join("streams"))
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    numbers.sort_unstable();
    numbers
}

/// The units of a `source_text` blob: UTF-8 in which a surrogate that stands
/// alone keeps its three-byte form and a pair is one four-byte form. The reader
/// checked the form when it read the blob.
fn units_of(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let lead = bytes[at];
        let (len, mut cp) = match lead {
            0..=0x7f => (1, lead as u32),
            0xc0..=0xdf => (2, (lead & 0x1f) as u32),
            0xe0..=0xef => (3, (lead & 0x0f) as u32),
            _ => (4, (lead & 0x07) as u32),
        };
        for k in 1..len {
            cp = cp << 6 | (bytes.get(at + k).copied().unwrap_or(0) & 0x3f) as u32;
        }
        at += len;
        if cp >= 0x1_0000 {
            let c = cp - 0x1_0000;
            out.push(0xd800 + (c >> 10) as u16);
            out.push(0xdc00 + (c & 0x3ff) as u16);
        } else {
            out.push(cp as u16);
        }
    }
    out
}

/// The `n` of a `mark(n)` that starts at unit `at` of `text`, as V8's decoder
/// reads it: the prefix, an optional minus, one or more digits and a closing
/// parenthesis.
fn mark_at(text: &[u16], at: usize) -> Option<i64> {
    const PREFIX: &[u8] = b"mark(";
    let rest = text.get(at..)?;
    if rest.len() < PREFIX.len()
        || !rest
            .iter()
            .zip(PREFIX)
            .all(|(unit, byte)| *unit == *byte as u16)
    {
        return None;
    }
    let mut at = PREFIX.len();
    let negative = rest.get(at) == Some(&(b'-' as u16));
    if negative {
        at += 1;
    }
    let (mut value, mut digits) = (0i64, 0);
    while let Some(unit) = rest
        .get(at)
        .copied()
        .filter(|u| (b'0' as u16..=b'9' as u16).contains(u))
    {
        value = value
            .saturating_mul(10)
            .saturating_add((unit - b'0' as u16) as i64);
        at += 1;
        digits += 1;
    }
    if digits == 0 || rest.get(at) != Some(&(b')' as u16)) {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// The `mark(n)` calls the replay reaches, in order. A call bytecode counts
/// when the position table has an entry at exactly its offset and the text of
/// its script has a `mark(n)` there, and `mark(-1)` (a request to stop) is not
/// a mark, as in the cctests.
struct Marks<'a> {
    texts: &'a HashMap<u32, Vec<u16>>,
    found: Vec<i64>,
}

impl Sink for Marks<'_> {
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        if f.kind != FrameKind::Js {
            return Flow::Go;
        }
        let Ok(code) = w.js_fn(f.id) else {
            return Flow::Go;
        };
        let Some(text) = w
            .reg
            .function(f.id)
            .and_then(|function| self.texts.get(&function.script_id))
        else {
            return Flow::Go;
        };
        for ordinal in from..to {
            let Some(insn) = code.insns.get(ordinal as usize).filter(|insn| insn.call) else {
                continue;
            };
            let Some(position) = code
                .position_at(insn.offset)
                .filter(|p| p.offset == insn.offset)
            else {
                continue;
            };
            if let Some(n) = mark_at(text, position.position as usize)
                && n >= 0
            {
                self.found.push(n);
            }
        }
        Flow::Go
    }
}

/// How a script's text in the stream stands to V8's file for it.
enum Text {
    Same,
    /// V8 wrote each lone surrogate as U+FFFD, which a UTF-8 file can hold.
    Lossy,
    Differs(String),
}

fn compare_text(stream: &[u8], file: &[u8], has_lone_surrogate: bool) -> Text {
    if stream == file {
        return Text::Same;
    }
    if has_lone_surrogate {
        let replaced: String = char::decode_utf16(units_of(stream))
            .map(|unit| unit.unwrap_or('\u{fffd}'))
            .collect();
        if replaced.as_bytes() == file {
            return Text::Lossy;
        }
    }
    let at = stream
        .iter()
        .zip(file)
        .position(|(a, b)| a != b)
        .unwrap_or(stream.len().min(file.len()));
    Text::Differs(format!(
        "the stream's text and V8's differ: first difference at byte {at} (the stream holds {} bytes, V8's file {})",
        stream.len(),
        file.len()
    ))
}

fn parse_marks(text: &str) -> Result<Vec<i64>, String> {
    text.lines()
        .enumerate()
        .map(|(n, line)| {
            line.trim()
                .parse::<i64>()
                .map_err(|_| format!("marks.txt line {} is not a number: {line:?}", n + 1))
        })
        .collect()
}

fn window(marks: &[i64], at: usize) -> String {
    let from = at.saturating_sub(8);
    marks[from.min(marks.len())..(at + 8).min(marks.len())]
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads one case's stream to its end and compares it with V8's files.
pub fn check_case(case: &Path) -> CaseReport {
    let name = case.file_name().map_or_else(
        || case.display().to_string(),
        |n| n.to_string_lossy().into(),
    );
    let mut report = CaseReport {
        name,
        ..CaseReport::default()
    };
    let numbers = stream_numbers(case);
    report.streams = numbers.len();
    if numbers.is_empty() {
        report.problems.push("the case holds no stream".into());
        return report;
    }
    if numbers.len() != 1 {
        report.problems.push(format!(
            "the case holds {} streams and marks.txt and scripts/ name one isolate's",
            numbers.len()
        ));
    }
    // The reader finds a recording at `<session>/recording` and keeps its
    // index beside it, so the case is seen through a link in a scratch
    // session: the dump itself is only read.
    let scratch = tempfile::tempdir().expect("a folder for the index");
    let linked = std::os::unix::fs::symlink(case, scratch.path().join("recording"))
        .map_err(|error| error.to_string())
        .and_then(|()| {
            Recording::open(scratch.path())
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "no recording folder".to_string())
        });
    let recording = match linked {
        Ok(recording) => recording,
        Err(error) => {
            report
                .problems
                .push(format!("the case cannot be opened: {error}"));
            return report;
        }
    };
    let mut found = None;
    for number in &numbers {
        let marks = check_stream(&recording, *number, scratch.path(), case, &mut report);
        if numbers.len() == 1 {
            found = marks;
        }
    }
    let Some(found) = found else {
        return report;
    };
    if report.light > 0 {
        return report;
    }
    report.marks = found.len();
    let expected = match fs::read_to_string(case.join("marks.txt")) {
        Ok(text) => parse_marks(&text),
        Err(error) => Err(format!("marks.txt cannot be read: {error}")),
    };
    match expected {
        Err(problem) => report.problems.push(problem),
        Ok(expected) if expected != found => {
            let at = expected
                .iter()
                .zip(&found)
                .position(|(a, b)| a != b)
                .unwrap_or(expected.len().min(found.len()));
            report.problems.push(format!(
                "mark calls differ: V8 made {}, the reader reached {}, first difference at call {at}\n    V8:     ...{}\n    reader: ...{}",
                expected.len(),
                found.len(),
                window(&expected, at),
                window(&found, at)
            ));
        }
        Ok(_) => {}
    }
    report
}

/// One stream of a case, and the problems found in it.
struct Stream<'a> {
    report: &'a mut CaseReport,
    number: u64,
}

impl Stream<'_> {
    fn problem(&mut self, what: impl std::fmt::Display) {
        self.report
            .problems
            .push(format!("stream {}: {what}", self.number));
    }
}

/// One stream: its chunks, its walk to the end, its scripts. Returns the
/// `mark()` calls the replay reached, when it could be replayed.
fn check_stream(
    recording: &Recording,
    number: u64,
    scratch: &Path,
    case: &Path,
    report: &mut CaseReport,
) -> Option<Vec<i64>> {
    let mut s = Stream { report, number };
    let reader = match StreamReader::open(recording, scratch, number, Arc::new(CodeCache::new())) {
        Ok(reader) => reader,
        Err(error) => {
            s.problem(format!("cannot be opened: {error}"));
            return None;
        }
    };
    let chunks = reader.files.chunks();
    if chunks.is_empty() {
        s.problem("holds no chunk file");
    }
    let mut first = 0;
    for chunk in &chunks {
        if let Some(damage) = &chunk.damage {
            s.problem(format!("chunk {} is damaged: {damage}", chunk.number));
        }
        if chunk.stream != number {
            s.problem(format!(
                "chunk {} says it belongs to stream {}",
                chunk.number, chunk.stream
            ));
        }
        if chunk.first != first {
            s.problem(format!(
                "chunk {} starts at word {}, not {first}",
                chunk.number, chunk.first
            ));
        }
        if chunk.header_words == 0 && chunk.words > 0 {
            s.problem(format!(
                "chunk {} still says it is being written, and holds {} words",
                chunk.number, chunk.words
            ));
        }
        first = chunk.first + chunk.words;
    }
    let built = match reader.build(None) {
        Ok(built) => built,
        Err(error) => {
            s.problem(format!("cannot be read: {error}"));
            return None;
        }
    };
    s.report.words += reader.files.contiguous_words();
    s.report.steps += built.step;
    if let Some(error) = &built.error {
        s.problem(format!("the reader stops: {error}"));
        return None;
    }
    if !built.reached_end || !built.drained {
        s.problem(format!(
            "the reader did not read to the last word (read {} of {}, drained {})",
            built.words_read, built.len_at_end, built.drained
        ));
    }
    if let Some(at) = built.cut {
        s.problem(format!("the stream ends inside the record at word {at}"));
    }
    if built.ended.is_none() {
        s.problem("the stream holds no stream_end");
    }
    if built.skipped_records != 0 {
        s.problem(format!(
            "{} records are of a kind this reader does not decode (the first at word {})",
            built.skipped_records,
            built.first_skipped.map_or(0, |(word, _, _)| word)
        ));
    }
    if let Some((word, reason)) = built.uncovered {
        s.problem(format!(
            "js_uncovered (reason {reason}) at word {word}: the stream does not describe all the JavaScript that ran"
        ));
    }
    match reader.verdict(None) {
        // A light stream has no steps to compare with marks.txt. What is judged
        // is that it reads whole and says of itself what the contract asks:
        // conditions 3 to 5, which need no manifest.
        Ok(verdict) if verdict.records == Some("inputs_only") => {
            s.report.light += 1;
            s.report.light_held += usize::from(verdict.inputs.held);
            if built.step != 0 {
                s.problem(format!("a light stream walked {} steps", built.step));
            }
            for condition in &verdict.conditions[2..] {
                if condition.state != "pass" {
                    s.problem(format!(
                        "condition {} is {}: {}",
                        condition.number,
                        condition.state,
                        condition.message.as_deref().unwrap_or("")
                    ));
                }
            }
        }
        Ok(verdict) => match verdict.coverage {
            None => s.problem("the stream holds no stream_begin"),
            Some(c) if c.bits & 1 == 0 && built.uncovered.is_none() && built.no_text.is_none() => {
                s.problem(format!(
                    "stream_begin claims coverage {:#x}, which lacks JavaScript",
                    c.bits
                ));
            }
            Some(_) => {}
        },
        Err(error) => s.problem(format!("has no verdict: {error}")),
    }
    let registry = match reader.registry() {
        Ok(registry) => registry,
        Err(error) => {
            s.problem(format!("holds no registry: {error}"));
            return None;
        }
    };
    // The text of each script, from the stream, and V8's file for it.
    let mut texts = HashMap::new();
    let mut named = HashSet::new();
    for script in &registry.scripts {
        s.report.scripts += 1;
        named.insert(script.id);
        let file = fs::read(case.join("scripts").join(format!("{}.js", script.id))).ok();
        if script.flags & script_flag::NO_SOURCE != 0 {
            if file.is_some() {
                s.problem(format!(
                    "script {} is written as having no source, and V8 still has it",
                    script.id
                ));
            } else {
                s.report.without_file += 1;
            }
            continue;
        }
        let bytes = registry
            .blob(script.blob)
            .ok_or_else(|| "its blob is not stored".to_string())
            .and_then(|info| blob_bytes(&reader.files, info, MAX_TEXT).map_err(|e| e.to_string()));
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => {
                s.problem(format!(
                    "the text of script {} cannot be read: {error}",
                    script.id
                ));
                continue;
            }
        };
        texts.insert(script.id, units_of(&bytes));
        let Some(file) = file else {
            s.report.without_file += 1;
            continue;
        };
        s.report.compared += 1;
        match compare_text(
            &bytes,
            &file,
            script.flags & script_flag::LONE_SURROGATE != 0,
        ) {
            Text::Same => {}
            Text::Lossy => s.report.lossy += 1,
            Text::Differs(what) => s.problem(format!(
                "script {} (starts at line offset {}, column offset {}): {what}",
                script.id, script.origin.line_offset, script.origin.column_offset
            )),
        }
    }
    let unseen = fs::read_dir(case.join("scripts"))
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name();
                    name.to_str()?.strip_suffix(".js")?.parse::<u32>().ok()
                })
                .filter(|id| !named.contains(id))
                .count()
        })
        .unwrap_or(0);
    s.report.unseen_files += unseen;
    // The replay.
    let mut sink = Marks {
        texts: &texts,
        found: Vec::new(),
    };
    let outcome = reader
        .walker_start()
        .and_then(|mut walker| walker.run(&mut sink));
    match outcome {
        Ok(Prog::End) => Some(sink.found),
        Ok(_) => {
            s.problem("the replay stopped before the end");
            None
        }
        Err(error) => {
            s.problem(format!("the replay stops: {error}"));
            None
        }
    }
}
