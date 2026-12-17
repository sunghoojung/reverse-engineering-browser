//! The artifact store as it is on disk, read to check the receiver's stop
//! record against it. The receiver says how many artifacts it accepted and
//! how long its manifest was; this reads the manifest and the blobs it names,
//! so a stop record that claims what the disk does not hold cannot read
//! complete.
//!
//! There are two reads. The cheap one (every answer) counts the manifest's
//! entries and looks at each blob it names: present, a regular file, the size
//! the entry names. The deep one (on request) also reads every blob and checks
//! its SHA-256 against the name it is stored under and the digest the entry
//! lists. A blob proven once is remembered by its size, modification time and
//! inode, so a later answer says the contents were checked only while the file
//! is the one that was read.
//!
//! A manifest of any length is read in steps: both reads stop at a deadline,
//! keep where they got to, and carry on from there at the next answer. A
//! store not read to its end says so and is never read as complete.
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub const MANIFEST_FILE: &str = "manifest.jsonl";
const BLOB_DIRECTORY: &str = "blobs";
/// The longest manifest line the receiver writes (a URL as long as Chromium
/// carries, escaped).
const LINE_BYTES: usize = crate::artifact_query::MANIFEST_RECORD_BYTES;
const READ_BYTES: usize = 256 * 1024;
/// Entries between looks at the clock when no blob is being read.
const CLOCK_EVERY: u64 = 128;
/// How long a finished cheap read is trusted before the blobs are looked at
/// again, so a blob removed after the answer is noticed.
const FRESH: Duration = Duration::from_secs(30);
/// Manifests whose progress is kept between answers, and blobs proven.
const REMEMBERED: usize = 4;
const PROVEN: usize = 200_000;

/// One manifest line as far as the check reads it.
#[derive(Deserialize)]
struct Entry {
    artifact_id: String,
    byte_size: u64,
    sha256: String,
    content_path: String,
}

/// How far one read of the manifest got, and what it found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Where the next unread line starts.
    pub(super) offset: u64,
    /// Lines that read as an entry.
    pub entries: u64,
    /// Lines that did not read, without a torn last line.
    pub damaged: u64,
    /// A last line that ends without its newline.
    pub torn: bool,
    /// Entries whose blob is not there.
    pub missing: u64,
    /// Entries whose blob is not a regular file of the size the entry names.
    pub changed: u64,
    /// Entries whose blob hashes to something else than its name (deep read).
    pub mismatched: u64,
    /// Entries whose blob is the file already proven by its digest.
    pub proven: u64,
    /// The read reached the end of the manifest as it was when it started.
    pub done: bool,
    /// The first thing found wrong, in words.
    pub first: Option<String>,
}

impl Pass {
    /// Lines that are not entries, a torn last line included.
    pub fn damaged(&self) -> u64 {
        self.damaged + u64::from(self.torn)
    }

    /// Where the read stands in the manifest.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    fn note(&mut self, problem: impl FnOnce() -> String) {
        if self.first.is_none() {
            self.first = Some(problem());
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Manifest {
    /// There is no manifest.
    Absent,
    /// There is one and it cannot be read; the text says why.
    Unreadable(String),
    Present {
        bytes: u64,
    },
}

/// What is known of the contents of the stored blobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents {
    /// There are no stored artifacts to check.
    Nothing,
    /// The files are there and have not been read.
    NotChecked,
    /// A deep read is under way.
    Checking { checked: u64, of: u64 },
    /// Every blob was read and hashes to its name.
    Checked,
    /// This many blobs hash to something else.
    Mismatch(u64),
}

/// The artifact store as one answer sees it.
#[derive(Clone, Debug)]
pub struct Store {
    pub manifest: Manifest,
    pub scan: Pass,
    /// The deep read, when it was asked for.
    pub deep: Option<Pass>,
}

impl Default for Store {
    /// A store that holds nothing and was read.
    fn default() -> Self {
        Self {
            manifest: Manifest::Absent,
            scan: Pass {
                done: true,
                ..Pass::default()
            },
            deep: None,
        }
    }
}

impl Store {
    pub fn contents(&self) -> Contents {
        if self.scan.entries == 0 && self.deep.as_ref().is_none_or(|deep| deep.entries == 0) {
            return Contents::Nothing;
        }
        if let Some(deep) = &self.deep {
            return if deep.mismatched > 0 {
                Contents::Mismatch(deep.mismatched)
            } else if deep.done && deep.missing == 0 && deep.changed == 0 {
                Contents::Checked
            } else if deep.done {
                // A blob that is missing or changed cannot have been read.
                Contents::NotChecked
            } else {
                Contents::Checking {
                    checked: deep.proven,
                    of: self.scan.entries.max(deep.entries),
                }
            };
        }
        if self.scan.done
            && self.scan.proven == self.scan.entries
            && self.scan.missing == 0
            && self.scan.changed == 0
        {
            Contents::Checked
        } else {
            Contents::NotChecked
        }
    }

    /// The qualifier a verdict must carry while the stored files were not
    /// read back: there is something stored, and it was not read.
    pub fn qualifier(&self) -> Option<&'static str> {
        matches!(
            self.contents(),
            Contents::NotChecked | Contents::Checking { .. }
        )
        .then_some(QUALIFIER)
    }
}

/// What an answer says while the contents are not read back.
pub const QUALIFIER: &str = "stored files present, contents not checked";

/// A file's identity for the proof cache: size, modification time and inode.
type Key = (u64, i64, i64, u64);

fn key(metadata: &std::fs::Metadata) -> Key {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino(),
        )
    }
    #[cfg(not(unix))]
    {
        (metadata.len(), 0, 0, 0)
    }
}

/// What names one version of the manifest: its length and its modification
/// and change times. A pass is only carried on, or reused, for the version it
/// read: the same length of other bytes moves a time.
type Stamp = (u64, i64, i64, i64, i64);

fn stamp(metadata: &std::fs::Metadata) -> Stamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        )
    }
    #[cfg(not(unix))]
    {
        (metadata.len(), 0, 0, 0, 0)
    }
}

struct Remembered {
    path: PathBuf,
    identity: (u64, u64),
    stamp: Stamp,
    /// When the passes were last carried on.
    seen: Instant,
    scan: Pass,
    deep: Pass,
    /// The last pass of each kind that reached the end of the manifest and
    /// was then started again. It stays the answer only while the new pass
    /// has not finished inside its time, so a store too large for one answer
    /// does not read complete on one answer and unfinished on the next.
    finished_scan: Option<(Instant, Pass)>,
    finished_deep: Option<(Instant, Pass)>,
}

static REMEMBERED_PASSES: Mutex<Vec<Remembered>> = Mutex::new(Vec::new());
/// Blobs whose contents were read and match their name, by that name.
static PROVEN_BLOBS: Mutex<Option<HashMap<String, Key>>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_proven(sha256: &str, found: Key) -> bool {
    locked(&PROVEN_BLOBS)
        .as_ref()
        .and_then(|proven| proven.get(sha256))
        .is_some_and(|known| *known == found)
}

fn prove(sha256: &str, found: Key) {
    let mut guard = locked(&PROVEN_BLOBS);
    let proven = guard.get_or_insert_with(HashMap::new);
    if proven.len() >= PROVEN {
        // A cache of proofs, not of rows: what is dropped is read again.
        proven.clear();
    }
    proven.insert(sha256.to_owned(), found);
}

/// Opens a regular file without following a symlink.
fn open_regular(path: &Path) -> std::io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match options.open(path) {
        Ok(file) if file.metadata()?.is_file() => Ok(Some(file)),
        Ok(_) => Err(std::io::Error::other("it is not a regular file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

enum Line {
    End,
    Entry,
    /// A line longer than a manifest line can be, skipped.
    Oversized,
    /// The last line, which has no newline.
    Torn,
}

/// The next line into `line`, without its newline, and the bytes it took.
/// A line past the limit is read to its end and dropped, so one huge line
/// cannot hold memory.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<(Line, u64)> {
    line.clear();
    let (mut taken, mut oversized) = (0u64, false);
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            let kind = if taken == 0 { Line::End } else { Line::Torn };
            return Ok((kind, taken));
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let part = newline.unwrap_or(buffer.len());
        if !oversized {
            if line.len() + part > LINE_BYTES {
                oversized = true;
                line.clear();
            } else {
                line.extend_from_slice(&buffer[..part]);
            }
        }
        let used = part + usize::from(newline.is_some());
        reader.consume(used);
        taken += used as u64;
        if newline.is_some() {
            let kind = if oversized {
                Line::Oversized
            } else {
                Line::Entry
            };
            return Ok((kind, taken));
        }
    }
}

fn hex_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Reads `blob` and compares its digest with `expected`. `None` when the
/// deadline passed before it was read.
fn digest_matches(
    blob: &Path,
    expected: &str,
    size: u64,
    deadline: Instant,
) -> Option<Result<(bool, Key), ()>> {
    let Ok(Some(mut file)) = open_regular(blob) else {
        return Some(Err(()));
    };
    let Ok(metadata) = file.metadata() else {
        return Some(Err(()));
    };
    if metadata.len() != size {
        return Some(Err(()));
    }
    let (mut hasher, mut buffer) = (Sha256::new(), vec![0u8; READ_BYTES]);
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return Some(Err(())),
        }
    }
    let matches = hex::encode(hasher.finalize()) == expected;
    Some(Ok((matches, key(&metadata))))
}

/// Reads the manifest from where `pass` stands to `length`, or to `deadline`.
fn advance(
    pass: &mut Pass,
    file: &mut File,
    artifacts: &Path,
    length: u64,
    deadline: Instant,
    hashing: bool,
) {
    pass.torn = false;
    if pass.offset >= length || file.seek(SeekFrom::Start(pass.offset)).is_err() {
        pass.done = pass.offset >= length;
        return;
    }
    pass.done = false;
    let mut reader = BufReader::with_capacity(READ_BYTES, file.take(length - pass.offset));
    let mut line = Vec::new();
    let mut steps = 0u64;
    loop {
        steps += 1;
        if steps.is_multiple_of(CLOCK_EVERY) && Instant::now() >= deadline {
            return;
        }
        let (kind, taken) = match next_line(&mut reader, &mut line) {
            Ok(read) => read,
            Err(_) => {
                pass.note(|| "the manifest could not be read to its end".to_owned());
                return;
            }
        };
        match kind {
            Line::End => {
                pass.done = true;
                return;
            }
            Line::Torn => {
                pass.torn = true;
                pass.note(|| "the manifest ends in a line that was never finished".to_owned());
                pass.done = true;
                return;
            }
            Line::Oversized => {
                pass.damaged += 1;
                pass.note(|| "the manifest holds a line longer than any record".to_owned());
            }
            Line::Entry if line.iter().all(u8::is_ascii_whitespace) => {}
            Line::Entry => match entry(&line) {
                Err(why) => {
                    pass.damaged += 1;
                    pass.note(|| format!("a manifest line is not an artifact record ({why})"));
                }
                Ok(entry) => {
                    if !check_blob(pass, &entry, artifacts, deadline, hashing) {
                        return;
                    }
                }
            },
        }
        pass.offset += taken;
    }
}

fn entry(line: &[u8]) -> Result<Entry, &'static str> {
    let entry: Entry = serde_json::from_slice(line).map_err(|_| "it does not read")?;
    if !hex_digest(&entry.sha256) {
        return Err("its digest is not a SHA-256");
    }
    if entry.content_path != format!("{BLOB_DIRECTORY}/{}.bin", entry.sha256) {
        return Err("it names a file other than its digest");
    }
    Ok(entry)
}

/// Looks at the blob `entry` names and counts what it finds. False when the
/// deadline passed before it could be read, so the entry is read again next.
fn check_blob(
    pass: &mut Pass,
    entry: &Entry,
    artifacts: &Path,
    deadline: Instant,
    hashing: bool,
) -> bool {
    let blob = artifacts
        .join(BLOB_DIRECTORY)
        .join(format!("{}.bin", entry.sha256));
    let label = || {
        format!(
            "artifact {} names blob {}",
            entry.artifact_id,
            &entry.sha256[..12]
        )
    };
    let metadata = std::fs::symlink_metadata(&blob);
    pass.entries += 1;
    let metadata = match metadata {
        Ok(metadata) if metadata.is_file() && metadata.len() == entry.byte_size => metadata,
        Ok(metadata) => {
            pass.changed += 1;
            pass.note(|| {
                if metadata.is_file() {
                    format!(
                        "{}, which holds {} bytes instead of {}",
                        label(),
                        metadata.len(),
                        entry.byte_size
                    )
                } else {
                    format!("{}, which is not a regular file", label())
                }
            });
            return true;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            pass.missing += 1;
            pass.note(|| format!("{}, which is missing", label()));
            return true;
        }
        Err(_) => {
            pass.changed += 1;
            pass.note(|| format!("{}, which cannot be read", label()));
            return true;
        }
    };
    let found = key(&metadata);
    if is_proven(&entry.sha256, found) {
        pass.proven += 1;
        return true;
    }
    if !hashing {
        return true;
    }
    match digest_matches(&blob, &entry.sha256, entry.byte_size, deadline) {
        None => {
            // Not read: it is not counted yet, so the next read starts here.
            pass.entries -= 1;
            false
        }
        Some(Err(())) => {
            pass.changed += 1;
            pass.note(|| format!("{}, which cannot be read back", label()));
            true
        }
        Some(Ok((true, read))) => {
            prove(&entry.sha256, read);
            pass.proven += 1;
            true
        }
        Some(Ok((false, _))) => {
            pass.mismatched += 1;
            pass.note(|| format!("{}, whose contents hash to something else", label()));
            true
        }
    }
}

/// The store under `artifacts`, read until `deadline`. `verify` asks for the
/// deep read of every blob as well.
pub fn read(artifacts: &Path, verify: bool, deadline: Instant) -> Store {
    let path = artifacts.join(MANIFEST_FILE);
    let mut file = match open_regular(&path) {
        Ok(Some(file)) => file,
        Ok(None) => return Store::default(),
        Err(error) => {
            return Store {
                manifest: Manifest::Unreadable(format!("it cannot be opened ({})", error.kind())),
                ..Store::default()
            };
        }
    };
    let Ok(metadata) = file.metadata() else {
        return Store {
            manifest: Manifest::Unreadable("it cannot be examined".to_owned()),
            ..Store::default()
        };
    };
    let length = metadata.len();
    let version = stamp(&metadata);
    let identity = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        }
        #[cfg(not(unix))]
        {
            (0, 0)
        }
    };
    // Taken out while it is read, so a second answer never waits for the
    // first; it reads from the start instead.
    let remembered = {
        let mut all = locked(&REMEMBERED_PASSES);
        all.iter()
            .position(|known| known.path == path)
            .map(|at| all.remove(at))
    };
    let fresh = |at: &Instant| at.elapsed() <= FRESH;
    let (mut scan, mut deep, mut finished_scan, mut finished_deep) = match remembered {
        // Only a read of the same version of the file carries on, and only
        // while it is recent: one left for longer starts again, so a blob
        // removed meanwhile is seen.
        Some(known) if known.identity == identity && known.stamp == version => {
            let recent = fresh(&known.seen);
            (
                if recent { known.scan } else { Pass::default() },
                if recent { known.deep } else { Pass::default() },
                known.finished_scan.filter(|(at, _)| fresh(at)),
                known.finished_deep.filter(|(at, _)| fresh(at)),
            )
        }
        _ => (Pass::default(), Pass::default(), None, None),
    };
    // A pass that reached the end last time is started again: a blob removed
    // since is seen by this one. The blobs proven by size, time and inode are
    // not read twice, so a deep read costs a stat each.
    if scan.done {
        finished_scan = Some((Instant::now(), std::mem::take(&mut scan)));
    }
    if verify && deep.done {
        finished_deep = Some((Instant::now(), std::mem::take(&mut deep)));
    }
    advance(&mut scan, &mut file, artifacts, length, deadline, false);
    if verify {
        advance(&mut deep, &mut file, artifacts, length, deadline, true);
        if deep.done {
            // The blobs just read are proven now, so the look at their sizes
            // is made again to count them, and later answers that do not ask
            // for the deep read still say what it found.
            scan = Pass::default();
            advance(&mut scan, &mut file, artifacts, length, deadline, false);
        }
    }
    let answer = |pass: &Pass, finished: &Option<(Instant, Pass)>| match finished {
        Some((_, last)) if !pass.done => last.clone(),
        _ => pass.clone(),
    };
    let (scan_answer, deep_answer) = (answer(&scan, &finished_scan), answer(&deep, &finished_deep));
    {
        let mut all = locked(&REMEMBERED_PASSES);
        if all.len() >= REMEMBERED {
            all.remove(0);
        }
        all.push(Remembered {
            path,
            identity,
            stamp: version,
            seen: Instant::now(),
            scan,
            deep,
            finished_scan,
            finished_deep,
        });
    }
    Store {
        manifest: Manifest::Present { bytes: length },
        scan: scan_answer,
        deep: verify.then_some(deep_answer),
    }
}

#[cfg(test)]
mod tests;
