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
//!
//! A read is kept for as long as the manifest and the blobs folder are the
//! ones it read, however long that is, so a poller that comes back every few
//! seconds finishes a store no single answer can read, and a finished read is
//! not made again for every answer. Removing or adding a blob changes the
//! folder, and appending to the manifest changes the manifest, so either
//! starts a new read. A blob changed in place leaves both as they were: the
//! stat of every blob is made again every `RECHECK`, and the deep read finds
//! what a change of contents does.
use crate::evidence::validate_artifact;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
/// How long a finished read of the blobs is trusted while the manifest and the
/// blobs folder stay as they were, before every blob is looked at again, so a
/// blob changed in place (which moves neither) is noticed. The earlier read
/// stays the answer while the new one is under way.
const RECHECK: Duration = Duration::from_secs(600);
/// Manifests whose progress is kept between answers, and blobs proven.
const REMEMBERED: usize = 4;
const PROVEN: usize = 200_000;

/// One manifest line as far as the check reads it.
struct Entry {
    artifact_id: String,
    byte_size: u64,
    sha256: String,
    content_path: String,
    canvas_image: bool,
}

/// The artifact ids a read listed, in manifest order. Shared, so an answer
/// takes a copy of a read of any size without copying its ids.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Ids(Arc<Vec<u64>>);

impl std::fmt::Debug for Ids {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Ids({})", self.0.len())
    }
}

impl Ids {
    pub fn as_slice(&self) -> &[u64] {
        &self.0
    }

    fn push(&mut self, id: u64) {
        Arc::make_mut(&mut self.0).push(id);
    }
}

impl From<Vec<u64>> for Ids {
    fn from(ids: Vec<u64>) -> Self {
        Self(Arc::new(ids))
    }
}

/// How far one read of the manifest got, and what it found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// Where the next unread line starts.
    pub(super) offset: u64,
    /// Lines that read as an entry.
    pub entries: u64,
    /// Lines read, blank ones and ones that are no entry included.
    pub(super) lines: u64,
    /// Lines that did not read, without a torn last line.
    pub damaged: u64,
    /// Entries whose artifact id an earlier entry already had. Known once the
    /// manifest was read to its end by the read that lists the ids.
    pub repeated: u64,
    /// The first line found damaged or repeated, in words.
    pub first_damage: Option<String>,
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
    /// The first blob found wrong, in words.
    pub first: Option<String>,
    /// The id of every entry counted, so the events that name artifacts can be
    /// compared with what the receiver stored. Only the cheap read lists them.
    pub ids: Ids,
    /// The size and digest of every canvas image among them, so a long URL can
    /// be recognized as one a script read out.
    pub canvas_images: Arc<BTreeSet<(u64, [u8; 32])>>,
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

    fn note_damage(&mut self, problem: impl FnOnce() -> String) {
        if self.first_damage.is_none() {
            self.first_damage = Some(problem());
        }
    }

    /// Ends the read at the end of the manifest.
    fn finish(&mut self) {
        self.done = true;
        let mut ids = self.ids.as_slice().to_vec();
        ids.sort_unstable();
        let repeats = ids.windows(2).filter(|pair| pair[0] == pair[1]);
        self.repeated = repeats.clone().count() as u64;
        if let Some(pair) = repeats.clone().next() {
            self.note_damage(|| format!("artifact {} is listed more than once", pair[0]));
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
    /// The blobs folder as the passes saw it, or none when it was absent.
    blobs: Option<Stamp>,
    scan: Pass,
    deep: Pass,
    /// When each kind of pass last reached the end of the manifest.
    scan_done_at: Option<Instant>,
    deep_done_at: Option<Instant>,
    /// The last pass of each kind that reached the end of the manifest and
    /// was then started again after `RECHECK`. It stays the answer until the
    /// new pass has finished, so a store too large for one answer does not
    /// read complete on one answer and unfinished on the next.
    finished_scan: Option<Pass>,
    finished_deep: Option<Pass>,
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
pub(super) fn open_regular(path: &Path) -> std::io::Result<Option<File>> {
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

pub(super) enum Line {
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
pub(super) fn next_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
) -> std::io::Result<(Line, u64)> {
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
                pass.note_damage(|| "it could not be read to its end".to_owned());
                return;
            }
        };
        let number = pass.lines + 1;
        match kind {
            Line::End => {
                pass.finish();
                return;
            }
            Line::Torn => {
                pass.torn = true;
                pass.note_damage(|| format!("line {number}, the last, was never finished"));
                pass.finish();
                return;
            }
            Line::Oversized => {
                pass.damaged += 1;
                pass.note_damage(|| format!("line {number} is longer than any record"));
            }
            Line::Entry if line.iter().all(u8::is_ascii_whitespace) => {}
            Line::Entry => match entry(&line) {
                Err(why) => {
                    pass.damaged += 1;
                    pass.note_damage(|| format!("line {number}: {why}"));
                }
                Ok((entry, id)) => {
                    if !check_blob(pass, &entry, id, artifacts, deadline, hashing) {
                        return;
                    }
                }
            },
        }
        pass.offset += taken;
        pass.lines = number;
    }
}

/// The entry a line holds. A line every reader of the manifest leaves out is
/// not one, whatever part of it reads: the artifact it names cannot be read.
fn entry(line: &[u8]) -> Result<(Entry, u64), &'static str> {
    let mut value: Value = serde_json::from_slice(line).map_err(|_| "it is not JSON")?;
    let field = |name: &str| value[name].as_str().unwrap_or_default().to_owned();
    let entry = Entry {
        artifact_id: field("artifact_id"),
        byte_size: value["byte_size"].as_u64().ok_or("it has no size")?,
        sha256: field("sha256"),
        content_path: field("content_path"),
        canvas_image: value["kind"] == "canvas_data_url",
    };
    if !hex_digest(&entry.sha256) {
        return Err("its digest is not a SHA-256");
    }
    if entry.content_path != format!("{BLOB_DIRECTORY}/{}.bin", entry.sha256) {
        return Err("it names a file other than its digest");
    }
    validate_artifact(&mut value).map_err(|_| "it is not an artifact record this version reads")?;
    // The receiver writes every id as a nonzero decimal string.
    let id = entry
        .artifact_id
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or("its artifact id is not a number")?;
    Ok((entry, id))
}

/// Looks at the blob `entry` names and counts what it finds. False when the
/// deadline passed before it could be read, so the entry is read again next.
fn check_blob(
    pass: &mut Pass,
    entry: &Entry,
    id: u64,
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
    if !hashing {
        pass.ids.push(id);
        let digest = hex::decode(&entry.sha256).ok();
        if let Some(digest) = digest
            .filter(|_| entry.canvas_image)
            .and_then(|digest| digest.try_into().ok())
        {
            Arc::make_mut(&mut pass.canvas_images).insert((entry.byte_size, digest));
        }
    }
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
    let blobs = std::fs::metadata(artifacts.join(BLOB_DIRECTORY))
        .ok()
        .map(|metadata| stamp(&metadata));
    // Taken out while it is read, so a second answer never waits for the
    // first; it reads from the start instead.
    let remembered = {
        let mut all = locked(&REMEMBERED_PASSES);
        all.iter()
            .position(|known| known.path == path)
            .map(|at| all.remove(at))
    };
    // Only a read of the same version of the manifest and of the blobs folder
    // carries on, and it does so however long ago it was made.
    let mut known = match remembered {
        Some(known)
            if known.identity == identity && known.stamp == version && known.blobs == blobs =>
        {
            known
        }
        _ => Remembered {
            path,
            identity,
            stamp: version,
            blobs,
            scan: Pass::default(),
            deep: Pass::default(),
            scan_done_at: None,
            deep_done_at: None,
            finished_scan: None,
            finished_deep: None,
        },
    };
    // A finished read is trusted for `RECHECK`, then started again, so a blob
    // changed in place is seen. The blobs proven by size, time and inode are
    // not read twice, so a deep read costs a stat each.
    let stale = |at: Option<Instant>| at.is_some_and(|at| at.elapsed() >= RECHECK);
    if known.scan.done && stale(known.scan_done_at) {
        known.finished_scan = Some(std::mem::take(&mut known.scan));
        known.scan_done_at = None;
    }
    // The deep read is asked for, so it is made again each time it is: the
    // blobs proven by size, time and inode cost a stat, and any other is read.
    if verify && known.deep.done {
        known.finished_deep = Some(std::mem::take(&mut known.deep));
        known.deep_done_at = None;
    }
    let deep_was_done = known.deep.done;
    advance(
        &mut known.scan,
        &mut file,
        artifacts,
        length,
        deadline,
        false,
    );
    if verify {
        advance(
            &mut known.deep,
            &mut file,
            artifacts,
            length,
            deadline,
            true,
        );
        if known.deep.done && !deep_was_done {
            // The blobs just read are proven now, so the look at their sizes
            // is made again to count them, and later answers that do not ask
            // for the deep read still say what it found.
            known.scan = Pass::default();
            advance(
                &mut known.scan,
                &mut file,
                artifacts,
                length,
                deadline,
                false,
            );
        }
    }
    let now = Instant::now();
    if known.scan.done {
        known.scan_done_at.get_or_insert(now);
        known.finished_scan = None;
    } else {
        known.scan_done_at = None;
    }
    if known.deep.done {
        known.deep_done_at.get_or_insert(now);
        known.finished_deep = None;
    } else {
        known.deep_done_at = None;
    }
    let answer = |pass: &Pass, finished: &Option<Pass>| match finished {
        Some(last) if !pass.done => last.clone(),
        _ => pass.clone(),
    };
    let (scan_answer, deep_answer) = (
        answer(&known.scan, &known.finished_scan),
        answer(&known.deep, &known.finished_deep),
    );
    {
        let mut all = locked(&REMEMBERED_PASSES);
        if all.len() >= REMEMBERED {
            all.remove(0);
        }
        all.push(known);
    }
    Store {
        manifest: Manifest::Present { bytes: length },
        scan: scan_answer,
        deep: verify.then_some(deep_answer),
    }
}

#[cfg(test)]
mod tests;
