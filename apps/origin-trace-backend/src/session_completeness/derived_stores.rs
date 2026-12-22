//! The two stores the broker derives from the events while it writes them:
//! the links between events, and the signal profile of each request. They
//! hold no captured event, so one that is gone is no lost evidence, but every
//! trace and profile is read from them, and without them an answer reads as
//! "nothing led here". The broker's stop record says how many lines it wrote to
//! each (protocol/capture-completeness-v1.md, "The derived stores").
use super::{
    Cause, Certainty, Inputs, artifact_store, broker::Ending, files::Record, plural, text,
};
use crate::file_stamp::Stamp;
use serde::de::IgnoredAny;
use serde_json::json;
use std::{
    fs::File,
    io::{BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

const READ_BYTES: usize = 256 * 1024;
/// Lines between looks at the clock.
const CLOCK_EVERY: u64 = 128;
const REMEMBERED: usize = 8;

/// How far the lines of a store were read, and what they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    offset: u64,
    pub count: u64,
    /// Lines that are not JSON, a last line without its newline included.
    pub damaged: u64,
    /// The first of them, counted from 1.
    pub first_damaged: Option<u64>,
    pub done: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Store {
    /// There is no such file.
    #[default]
    Absent,
    /// There is one and it cannot be read; the text says why.
    Unreadable(String),
    Read(Lines),
}

/// Both stores, each with its file name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Derived {
    pub trace: (String, Store),
    pub signals: (String, Store),
}

/// Stores read before, so one that did not change is not read again.
static SEEN: Mutex<Vec<(PathBuf, Stamp, Lines)>> = Mutex::new(Vec::new());

fn advance(lines: &mut Lines, file: &mut File, deadline: Instant) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(lines.offset))?;
    let mut reader = BufReader::with_capacity(READ_BYTES, file);
    let mut line = Vec::new();
    let mut steps = 0u64;
    loop {
        steps += 1;
        if steps.is_multiple_of(CLOCK_EVERY) && Instant::now() >= deadline {
            return Ok(());
        }
        let (kind, taken) = artifact_store::next_line(&mut reader, &mut line)?;
        let whole = match kind {
            artifact_store::Line::End => {
                lines.done = true;
                return Ok(());
            }
            artifact_store::Line::Torn | artifact_store::Line::Oversized => false,
            artifact_store::Line::Entry => serde_json::from_slice::<IgnoredAny>(&line).is_ok(),
        };
        lines.count += 1;
        if !whole {
            lines.damaged += 1;
            lines.first_damaged.get_or_insert(lines.count);
        }
        lines.offset += taken;
    }
}

fn store(path: &Path, deadline: Instant) -> Store {
    let opened = artifact_store::open_regular(path).and_then(|file| {
        let Some(file) = file else { return Ok(None) };
        let stamp = Stamp::of(&file.metadata()?);
        Ok(Some((file, stamp)))
    });
    let (mut file, stamp) = match opened {
        Ok(Some(opened)) => opened,
        Ok(None) => return Store::Absent,
        Err(error) => return Store::Unreadable(format!("it cannot be opened ({})", error.kind())),
    };
    let held = || SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut lines = held()
        .iter()
        .find(|(seen, read, _)| seen == path && *read == stamp)
        .map(|(_, _, lines)| lines.clone())
        .unwrap_or_default();
    if !lines.done {
        if let Err(error) = advance(&mut lines, &mut file, deadline) {
            return Store::Unreadable(format!("it cannot be read ({})", error.kind()));
        }
        let mut seen = held();
        seen.retain(|(known, _, _)| known != path);
        if seen.len() >= REMEMBERED {
            seen.remove(0);
        }
        seen.push((path.to_owned(), stamp, lines.clone()));
    }
    Store::Read(lines)
}

/// Both stores as they are on disk, read until `deadline`. A `live` session's
/// are still written, so there is nothing to compare yet.
pub fn read(trace: &Path, signals: &Path, live: bool, deadline: Instant) -> Derived {
    if live {
        return Derived::default();
    }
    let one = |path: &Path| {
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        (name, store(path, deadline))
    };
    Derived {
        trace: one(trace),
        signals: one(signals),
    }
}

/// Compares both stores with what the broker says it wrote to them. A clear
/// empties them on purpose, and a broker that did not stop cleanly may have
/// written less than a whole line.
pub(super) fn assess(inputs: &Inputs<'_>, ending: Ending, causes: &mut Vec<Cause>) {
    let files = inputs.files;
    let Record::Present(record) = &files.broker_stop else {
        return;
    };
    if files.clears.is_some() || !matches!(ending, Ending::Clean | Ending::Unclean) {
        return;
    }
    for ((name, store), written, holds, without) in [
        (
            &files.derived.trace,
            &record["stores"]["origin_trace_lines"],
            "links between events",
            "an origin trace shows no relationship where one was observed",
        ),
        (
            &files.derived.signals,
            &record["stores"]["request_signal_lines"],
            "request signal profiles",
            "a request shows no signal profile where one was made",
        ),
    ] {
        // A stop record that does not hold the count is a cause of its own.
        let Some(written) = written.as_u64() else {
            continue;
        };
        let kept =
            "The events they were made from are in the event store, so this is no lost evidence";
        let (code, message) = match store {
            Store::Absent if written == 0 => continue,
            Store::Absent => (
                "derived_store_missing",
                format!(
                    "{name} is gone. The event broker wrote {} of {holds} into it. Without it {without}. {kept}.",
                    plural(written, "line", "lines")
                ),
            ),
            Store::Unreadable(why) => (
                "derived_store_damaged",
                format!("{name} cannot be used: {why}. Without it {without}. {kept}."),
            ),
            Store::Read(lines) if !lines.done => (
                "derived_store_unchecked",
                format!(
                    "{name} was read to byte {}, so it is not compared with what the event broker wrote yet. Ask again in a moment.",
                    lines.offset
                ),
            ),
            // What a broker that failed wrote last may not be whole.
            Store::Read(_) if ending != Ending::Clean => continue,
            Store::Read(lines) if lines.count != written || lines.damaged > 0 => {
                let mut wrong = Vec::new();
                if lines.count != written {
                    wrong.push(format!(
                        "it holds {} and the event broker wrote {written}",
                        plural(lines.count, "line", "lines")
                    ));
                }
                if let Some(first) = lines.first_damaged {
                    wrong.push(format!(
                        "{} not JSON, the first at line {first}",
                        plural(lines.damaged, "line is", "lines are")
                    ));
                }
                (
                    "derived_store_damaged",
                    format!(
                        "{name} is not what the event broker wrote: {}. Where its {holds} are wrong or gone, {without}. {kept}.",
                        wrong.join(", and ")
                    ),
                )
            }
            Store::Read(_) => continue,
        };
        let mut cause = Cause::new(code, Certainty::Unproven, message)
            .with("file", json!(name))
            .with("lines_written", json!(text(written)));
        if let Store::Read(lines) = store
            && lines.done
        {
            cause = cause.with("lines_found", json!(text(lines.count)));
        }
        causes.push(cause);
    }
}
