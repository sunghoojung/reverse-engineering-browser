//! The files of a recording as they are now (protocol/capture-completeness-v1.md,
//! "The files of the recording"). The verifier's report says what they were when
//! the session ended. This says whether they still are: each chunk file the
//! manifest lists is there and has the header and size it lists, and one that
//! changed since the report, or every one when the contents are asked for,
//! still hashes to its digest. A file that is gone or changed is named by its
//! path in the session folder.
use super::{
    Cause, Certainty, Inputs, LISTED, files, plural,
    recording::{self, FOLDER, REPORT_FILE},
    text,
};
use crate::file_stamp::Stamp;
use crate::recording_stream::{
    chunk_check,
    source::{self, ChunkMeta, Manifest, ManifestStream},
    verify::chunk_fault,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

const MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
/// Session folders whose files are remembered between answers.
const REMEMBERED: usize = 4;

/// Some files, by path in the session folder, and what is wrong with them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Named {
    pub count: u64,
    /// The first of them.
    pub first: Vec<String>,
}

impl Named {
    fn add(&mut self, name: impl FnOnce() -> String) {
        self.count += 1;
        if self.first.len() < LISTED {
            self.first.push(name());
        }
    }

    fn one(name: &str) -> Self {
        Self {
            count: 1,
            first: vec![name.to_owned()],
        }
    }
}

/// What the recording's folder holds of what it held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    /// Chunk files the manifest lists; None when there is no manifest to read.
    pub listed: Option<u64>,
    /// Files that are gone: the folder, the manifest, or chunks it lists.
    pub missing: Named,
    /// Chunk files that are not what the manifest lists, with why.
    pub damaged: Named,
    /// Streams and chunks the manifest does not list.
    pub unlisted: Named,
    /// Chunk files whose words were read and hash to their digest.
    pub hashed: u64,
    /// Chunk files that changed after the report and were not read yet.
    pub unchecked: Named,
    /// Every chunk was asked to be read back.
    pub verify: bool,
}

/// One chunk file as it was last looked at.
struct Seen {
    chunk: ChunkMeta,
    /// The digest it was compared with, and whether it matched.
    compared: Option<(String, bool)>,
    /// It changed while this backend was looking, whatever its times say.
    changed: bool,
}

type Folder = (PathBuf, HashMap<PathBuf, Seen>);
static FOLDERS: Mutex<Vec<Folder>> = Mutex::new(Vec::new());
/// The last manifest read, by its path and stamp.
type Read = (PathBuf, Stamp, Option<Arc<Manifest>>);
static MANIFEST: Mutex<Option<Read>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn stamp(path: &Path) -> Option<Stamp> {
    std::fs::metadata(path)
        .ok()
        .map(|metadata| Stamp::of(&metadata))
}

/// The manifest at `path`, or none when it is missing or does not read, which
/// `recording` names.
fn manifest(path: &Path) -> Option<Arc<Manifest>> {
    let found = stamp(path)?;
    if let Some((held, read, manifest)) = locked(&MANIFEST).as_ref()
        && held == path
        && *read == found
    {
        return manifest.clone();
    }
    let manifest = files::read_regular(path, MANIFEST_BYTES)
        .ok()
        .flatten()
        .and_then(|bytes| Manifest::parse(&bytes).ok())
        .map(Arc::new);
    *locked(&MANIFEST) = Some((path.to_owned(), found, manifest.clone()));
    manifest
}

/// The recording in the session folder `directory`, whose recorder is
/// `active` or not. The chunks that have to be hashed are, until `deadline`,
/// and one of them in any case, so asking again always gets further.
pub fn read(directory: &Path, active: bool, verify: bool, deadline: Instant) -> Stored {
    let mut stored = Stored {
        verify,
        ..Stored::default()
    };
    // The files move under a recorder that still runs.
    if active {
        return stored;
    }
    let folder = directory.join(FOLDER);
    let path = folder.join("manifest.json");
    let Some(manifest) = manifest(&path) else {
        if !path.exists() && recording::was_recorded(directory) {
            stored.missing = Named::one(if folder.is_dir() {
                "recording/manifest.json"
            } else {
                "recording/"
            });
        }
        return stored;
    };
    // Taken out while it is read, so a second answer never waits for the
    // first; it looks at the files again instead.
    let mut seen = {
        let mut folders = locked(&FOLDERS);
        folders
            .iter()
            .position(|(path, _)| *path == folder)
            .map(|at| folders.remove(at).1)
            .unwrap_or_default()
    };
    let mut look = Look {
        reported: stamp(&directory.join(REPORT_FILE)).map(|report| report.modified),
        deadline,
        hashed_one: false,
        seen: &mut seen,
        stored: &mut stored,
    };
    look.stored.listed = Some(0);
    for stream in &manifest.streams {
        if stream.state != "writing" {
            look.stream(&folder, stream);
        }
    }
    if manifest.closed {
        unlisted(&folder, &manifest, &mut stored.unlisted);
    }
    let mut folders = locked(&FOLDERS);
    if folders.len() >= REMEMBERED {
        folders.remove(0);
    }
    folders.push((folder, seen));
    stored
}

struct Look<'a> {
    /// When the verifier's report was written: what changed later was not
    /// what it read.
    reported: Option<i64>,
    deadline: Instant,
    hashed_one: bool,
    seen: &'a mut HashMap<PathBuf, Seen>,
    stored: &'a mut Stored,
}

impl Look<'_> {
    fn stream(&mut self, folder: &Path, stream: &ManifestStream) {
        let directory = folder.join("streams").join(stream.stream.to_string());
        let mut first = 0u64;
        for (n, listed) in stream.chunks.iter().enumerate() {
            let name = || format!("{FOLDER}/streams/{}/{n}.rebr", stream.stream);
            let path = directory.join(format!("{n}.rebr"));
            *self.stored.listed.get_or_insert(0) += 1;
            match self.chunk(&path, n as u64) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.stored.missing.add(name);
                }
                Err(error) => {
                    self.stored
                        .damaged
                        .add(|| format!("{} cannot be read ({})", name(), error.kind()));
                }
                Ok(()) => {
                    let fault = chunk_fault(stream, n, &self.seen[&path].chunk, first);
                    match (fault, &listed.sha256) {
                        (Some(fault), _) => {
                            self.stored.damaged.add(|| format!("{} {fault}", name()));
                        }
                        (None, Some(digest)) => self.words(&path, digest, name),
                        // The verifier's report names a chunk with no digest.
                        (None, None) => {}
                    }
                }
            }
            first = first.saturating_add(listed.words);
        }
    }

    /// Looks at the header of a chunk file, unless it is the file it was.
    fn chunk(&mut self, path: &Path, number: u64) -> std::io::Result<()> {
        let now = Stamp::of(&std::fs::metadata(path)?);
        let held = self.seen.get(path);
        if held.is_some_and(|held| held.chunk.stamp == now) {
            return Ok(());
        }
        let seen = Seen {
            chunk: source::parse_chunk(path, number)?,
            compared: None,
            changed: held.is_some(),
        };
        self.seen.insert(path.to_owned(), seen);
        Ok(())
    }

    /// Compares the words of a chunk file with their digest when they have to
    /// be, and counts what is known of them.
    fn words(&mut self, path: &Path, digest: &str, name: impl Fn() -> String) {
        let seen = self
            .seen
            .get_mut(path)
            .expect("the chunk was just looked at");
        let known = |seen: &Seen| {
            seen.compared
                .as_ref()
                .filter(|(with, _)| with == digest)
                .map(|(_, matched)| *matched)
        };
        let changed = seen.changed
            || self
                .reported
                .is_some_and(|reported| seen.chunk.stamp.modified > reported);
        if known(seen).is_none() && (changed || self.stored.verify) {
            if self.hashed_one && Instant::now() >= self.deadline {
                if changed {
                    self.stored.unchecked.add(name);
                }
                return;
            }
            self.hashed_one = true;
            match chunk_check::hash(path, seen.chunk.words) {
                Ok((found, read)) if read == seen.chunk.stamp => {
                    let matched = found.eq_ignore_ascii_case(digest);
                    seen.compared = Some((digest.to_owned(), matched));
                }
                // It changed while it was read: the next answer looks again.
                Ok(_) => return self.stored.unchecked.add(name),
                Err(error) => {
                    self.stored
                        .damaged
                        .add(|| format!("{} cannot be read ({})", name(), error.kind()));
                    return;
                }
            }
        }
        match known(seen) {
            Some(true) => self.stored.hashed += 1,
            Some(false) => self
                .stored
                .damaged
                .add(|| format!("{} does not hash to its digest", name())),
            None => {}
        }
    }
}

/// The streams and chunks in the folder that the manifest does not list. Names
/// that are not the recorder's are not part of the recording.
fn unlisted(folder: &Path, manifest: &Manifest, found: &mut Named) {
    let streams = folder.join("streams");
    let numbers = |directory: &Path, suffix: &str| -> Vec<u64> {
        let mut numbers: Vec<u64> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| source::digits(entry.file_name().to_str()?.strip_suffix(suffix)?))
            .collect();
        numbers.sort_unstable();
        numbers
    };
    for stream in numbers(&streams, "") {
        let directory = streams.join(stream.to_string());
        match manifest.stream(stream) {
            None if directory.is_dir() => found.add(|| format!("{FOLDER}/streams/{stream}/")),
            None => {}
            Some(entry) => {
                for chunk in numbers(&directory, ".rebr") {
                    if chunk >= entry.chunks.len() as u64 {
                        found.add(|| format!("{FOLDER}/streams/{stream}/{chunk}.rebr"));
                    }
                }
            }
        }
    }
}

/// A cause that names files, the first in its message and more in `files`.
fn cause(
    code: &'static str,
    certainty: Certainty,
    named: &Named,
    message: impl FnOnce(&str) -> String,
) -> Cause {
    let first = named.first.first().map_or("", String::as_str);
    let others = named.count - 1;
    let subject = match others {
        0 => first.to_owned(),
        _ => format!(
            "{first} (and {})",
            plural(others, "more file", "more files")
        ),
    };
    Cause::new(code, certainty, message(&subject))
        .count(named.count)
        .with("files", json!(named.first))
        .with(
            "files_omitted",
            json!(text(named.count - named.first.len() as u64)),
        )
}

/// What the files add to the verdict of a recording that has ended, and the
/// `files` part of the answer's `recording`.
pub(super) fn assess(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) -> Value {
    let stored = &inputs.files.recording_files;
    if stored.missing.count > 0 {
        causes.push(cause(
            "recording_files_missing",
            Certainty::Loss,
            &stored.missing,
            |files| {
                format!(
                    "The recording lost a file it had when it was closed: {files}. What was recorded in it cannot be read."
                )
            },
        ));
    }
    if stored.damaged.count > 0 {
        causes.push(cause(
            "recording_files_damaged",
            Certainty::Loss,
            &stored.damaged,
            |files| {
                format!(
                    "A file of the recording is not the one that was recorded: {files}. list_recording_streams says what can still be read."
                )
            },
        ));
    }
    if stored.unlisted.count > 0 {
        causes.push(cause(
            "recording_files_unlisted",
            Certainty::Unproven,
            &stored.unlisted,
            |files| {
                format!(
                    "The recording's folder holds a file its manifest does not list: {files}. The manifest does not describe all of the recording, so it is not shown to be whole."
                )
            },
        ));
    }
    if stored.unchecked.count > 0 {
        causes.push(cause(
            "recording_files_unchecked",
            Certainty::Unproven,
            &stored.unchecked,
            |files| {
                format!(
                    "A file of the recording changed after the recording was verified and is not compared with its digest yet: {files}. Ask again in a moment."
                )
            },
        ));
    }
    json!({
        "listed": stored.listed.map(text),
        "missing": text(stored.missing.count),
        "damaged": text(stored.damaged.count),
        "unlisted": text(stored.unlisted.count),
        "unchecked": text(stored.unchecked.count),
        "read_back": text(stored.hashed),
    })
}

/// What a verdict that holds must say while the files were asked to be read
/// back and not all of them were.
pub(super) fn qualifier(stored: &Stored) -> Option<String> {
    let listed = stored.listed.filter(|listed| stored.hashed < *listed)?;
    stored.verify.then(|| {
        format!(
            "recording files read back: {} of {listed}, ask again for the rest",
            stored.hashed
        )
    })
}
