//! The replays of a session's recording (`tools/replay-recording.py`), each in
//! a folder of its own beside it: `recording-replays/<number>/`. Its
//! `recording/` has the shape of a recording, so the reader of recordings reads
//! it too, and its `run.json` says what the replay was.
//!
//! What a replay wrote is derived. Every answer read from one says so, and a
//! replay that did not end with a verdict is listed and never read.
use super::{
    error::{Reason, Result, StreamError},
    source::digits,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub const FOLDER: &str = "recording-replays";
/// What the job for the states of VMs knows of a replay it made, beside its states
/// ([`crate::vm_replay`]).
pub const FOLLOWED: &str = "followed.json";
/// The launcher writes a few KiB: it cuts every text it takes from the program.
const MOST_RUN: u64 = 1 << 20;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Replay {
    pub number: u64,
    /// Always true: nothing in a replay was captured from a page.
    pub derived: bool,
    /// `matched`, `matched_incomplete`, `left`, `refused` or `failed`, and
    /// `unfinished` for a folder whose run left no answer: it still runs, or it
    /// was stopped.
    pub verdict: &'static str,
    /// The stream of the recording that was played.
    pub recorded_stream: Option<u64>,
    /// The word of that stream up to which the replay agreed with it. The words
    /// of the replay are counted anew: [`super::replay_point`] finds the one that
    /// stands there.
    pub agreed_to_word: Option<u64>,
}

impl Replay {
    /// Whether it ended before the recording did, so that the steps it goes on
    /// with are its own.
    pub fn went_its_own_way(&self) -> bool {
        matches!(self.verdict, "left" | "refused")
    }

    pub fn has_an_answer(&self) -> bool {
        !matches!(self.verdict, "failed" | "unfinished")
    }
}

/// A small file of a replay's folder, `None` when there is none that can be read.
fn read(path: &Path) -> Option<Value> {
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MOST_RUN + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MOST_RUN {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// What the launcher wrote of a run, `None` when there is no such file or it is
/// not one the launcher writes.
fn run_of(folder: &Path) -> Option<Value> {
    read(&folder.join("run.json")).filter(|run| run["schema"] == "reb-recording-replay-run-v1")
}

/// The numbers of the replays that this one took the place of.
pub fn replaces(folder: &Path) -> Vec<u64> {
    let known = read(&folder.join(FOLLOWED)).unwrap_or_default();
    let gone = known["replaces"].as_array().into_iter().flatten();
    gone.filter_map(Value::as_u64).collect()
}

/// The replay that took the place of one that is gone.
fn successor(session: &Path, number: u64) -> Option<u64> {
    let replays = session.join(FOLDER);
    let all = list(session).ok()?.into_iter().rev().map(|one| one.number);
    all.into_iter()
        .find(|one| replaces(&replays.join(one.to_string())).contains(&number))
}

fn describe(number: u64, folder: &Path) -> Replay {
    let run = run_of(folder);
    let said = |key: &str| run.as_ref().and_then(|run| run[key].as_u64());
    Replay {
        number,
        derived: true,
        verdict: match run.as_ref().map(|run| run["verdict"].as_str()) {
            None => "unfinished",
            Some(Some("matched")) => "matched",
            Some(Some("matched_incomplete")) => "matched_incomplete",
            Some(Some("left")) => "left",
            Some(Some("refused")) => "refused",
            Some(_) => "failed",
        },
        recorded_stream: said("stream"),
        agreed_to_word: said("word"),
    }
}

/// A folder and no link to one: a replay stands where the session keeps it.
fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

/// Every replay of a session's recording, oldest first.
pub fn list(session: &Path) -> Result<Vec<Replay>> {
    let replays = session.join(FOLDER);
    if !is_folder(&replays) {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&replays)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Some(number) = entry.file_name().to_str().and_then(digits)
        {
            found.push(describe(number, &entry.path()));
        }
    }
    found.sort_unstable_by_key(|replay| replay.number);
    Ok(found)
}

/// The folder of one replay, to be read as a session's, and what it is.
pub fn open(session: &Path, number: u64) -> Result<(PathBuf, Replay)> {
    let replays = session.join(FOLDER);
    let folder = replays.join(number.to_string());
    if !is_folder(&replays) || !is_folder(&folder) {
        let successor = successor(session, number).map_or(String::new(), |newer| {
            format!(": replay {newer} has the same places and replaced it")
        });
        return Err(StreamError::new(
            Reason::Undefined,
            format!("this session has no replay {number}{successor}"),
        ));
    }
    let replay = describe(number, &folder);
    if !replay.has_an_answer() {
        return Err(StreamError::new(
            Reason::Undefined,
            format!(
                "replay {number} is {}: only a replay that ended with a verdict is read",
                replay.verdict
            ),
        ));
    }
    Ok((folder, replay))
}
