//! The stored files of a recording: the manifest, the chunks of each stream
//! and a bounded reader over them (`protocol/native-recording-stream-v1.md`,
//! "Stored files").
//!
//! Nothing here loads a stream. A reader asks for a range of words and gets
//! those words, so a stream of any length is read with a buffer the caller
//! sizes. A stream still being written is read the same way: its last chunk
//! is measured again whenever a reader reaches the end of what it knew.
use super::error::{Reason, Result, StreamError};
use crate::count_text::plural;
use crate::file_stamp::Stamp;
use crate::session_completeness::recording::{REPORT_FILE, was_recorded};
use serde_json::Value;
use std::{
    fs::File,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const CHUNK_HEADER_BYTES: u64 = 64;
/// Words in every chunk of a stream but its last (16 MiB).
pub const CHUNK_WORDS: u64 = 2_097_152;
const CHUNK_MAGIC: &[u8; 8] = b"REBCHNK1";
const MANIFEST_SCHEMA: &str = "reb-recording-manifest-v1";
const OPEN_FILES: usize = 8;

/// Where words come from. `len` is what is readable now and only grows.
pub trait WordSource: Send + Sync {
    fn len(&self) -> u64;
    /// Fills `out` with the words from `first` on and says how many it filled.
    fn read(&self, first: u64, out: &mut [u64]) -> Result<usize>;
    /// Whether the last word is the one in progress when its producer died.
    /// It holds a branch word, an entry or a header, but it is no evidence
    /// among the words of a record: V8 prepares each of those as an empty
    /// branch word before it stores the real one.
    fn last_word_untrusted(&self) -> bool {
        false
    }
    /// Whether more words can still come. What the code after the last word
    /// did is then not settled: the next word can say that it did not run.
    fn growing(&self) -> bool {
        false
    }
}

/// A source whose producer was killed.
pub struct ProducerGone<S>(pub S);

impl<S: WordSource> WordSource for ProducerGone<S> {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read(&self, first: u64, out: &mut [u64]) -> Result<usize> {
        self.0.read(first, out)
    }
    fn last_word_untrusted(&self) -> bool {
        true
    }
}

/// Words held in memory: the source of every test and of nothing else.
pub struct MemorySource(pub Vec<u64>);

impl WordSource for MemorySource {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read(&self, first: u64, out: &mut [u64]) -> Result<usize> {
        let first = first.min(self.0.len() as u64) as usize;
        let n = out.len().min(self.0.len() - first);
        out[..n].copy_from_slice(&self.0[first..first + n]);
        Ok(n)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestChunk {
    pub words: u64,
    /// `None` for a chunk the recorder still writes: its digest exists once
    /// the chunk is closed.
    pub sha256: Option<String>,
}

/// The states a stream has in the manifest.
pub const STATES: [&str; 6] = [
    "writing",
    "ended",
    "producer_gone",
    "gave_up",
    "disk_full",
    "lost",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestStream {
    pub stream: u64,
    pub process_id: u64,
    pub thread_id: u64,
    pub thread_kind: u32,
    pub state: String,
    pub words: u64,
    pub discarded_words: u64,
    pub chunks: Vec<ManifestChunk>,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub session_id: String,
    pub closed: bool,
    /// Reasons that concern the whole session.
    pub incomplete: Vec<String>,
    pub streams: Vec<ManifestStream>,
}

/// Whether a name is made of decimal digits and nothing else: what the
/// recorder names a stream's folder, and the stem of a chunk file. Anything
/// else in those places (a file browser's `.DS_Store`) is not part of the
/// recording.
pub fn digits(name: &str) -> Option<u64> {
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))
        .then(|| name.parse().ok())
        .flatten()
}

fn number(
    object: &serde_json::Map<String, Value>,
    key: &str,
    max: u64,
) -> std::result::Result<u64, String> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .filter(|n| *n <= max)
        .ok_or_else(|| format!("the key \"{key}\" is missing or not a number that fits"))
}

impl Manifest {
    /// Reads the manifest as the recorder's own parser does: every key it
    /// needs, no stream listed twice, a state it knows.
    pub fn parse(bytes: &[u8]) -> std::result::Result<Manifest, String> {
        let root: Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("manifest.json is not JSON: {error}"))?;
        let root = root
            .as_object()
            .ok_or("the manifest is not a JSON object")?;
        if root.get("schema").and_then(Value::as_str) != Some(MANIFEST_SCHEMA) {
            return Err(format!("the schema is not {MANIFEST_SCHEMA}"));
        }
        let session_id = root
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| digits(s).is_some())
            .ok_or("the key \"session_id\" is missing or not a decimal string")?
            .to_string();
        let closed = root
            .get("closed")
            .and_then(Value::as_bool)
            .ok_or("the key \"closed\" is missing or not true or false")?;
        let incomplete = root
            .get("incomplete")
            .and_then(Value::as_array)
            .ok_or("the key \"incomplete\" is missing or not a list")?
            .iter()
            .map(|reason| {
                reason
                    .as_str()
                    .map(str::to_string)
                    .ok_or("an entry of \"incomplete\" is not text")
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut streams: Vec<ManifestStream> = Vec::new();
        for entry in root
            .get("streams")
            .and_then(Value::as_array)
            .ok_or("the key \"streams\" is missing or not a list")?
        {
            let entry = entry
                .as_object()
                .ok_or("an entry of \"streams\" is not an object")?;
            let stream =
                number(entry, "stream", u64::MAX).map_err(|e| format!("stream entry: {e}"))?;
            let fail = |e: String| format!("stream {stream}: {e}");
            if streams.iter().any(|s| s.stream == stream) {
                return Err(format!("stream {stream} is listed more than once"));
            }
            let state = entry
                .get("state")
                .and_then(Value::as_str)
                .filter(|s| STATES.contains(s))
                .ok_or_else(|| fail("\"state\" is missing or unknown".into()))?
                .to_string();
            let mut chunks = Vec::new();
            for chunk in entry
                .get("chunks")
                .and_then(Value::as_array)
                .ok_or_else(|| fail("\"chunks\" is missing or not a list".into()))?
            {
                let chunk = chunk
                    .as_object()
                    .ok_or_else(|| fail("a chunk entry is malformed".into()))?;
                let words = number(chunk, "words", u64::MAX)
                    .map_err(|_| fail("a chunk entry is malformed".into()))?;
                let sha256 = match chunk.get("sha256") {
                    Some(Value::String(text)) => Some(text.clone()),
                    Some(Value::Null) => None,
                    _ => return Err(fail("a chunk has no \"sha256\"".into())),
                };
                chunks.push(ManifestChunk { words, sha256 });
            }
            streams.push(ManifestStream {
                stream,
                process_id: number(entry, "process_id", u32::MAX as u64).map_err(&fail)?,
                thread_id: number(entry, "thread_id", u32::MAX as u64).map_err(&fail)?,
                thread_kind: number(entry, "thread_kind", u32::MAX as u64).map_err(&fail)? as u32,
                state,
                words: number(entry, "words", u64::MAX).map_err(&fail)?,
                discarded_words: number(entry, "discarded_words", u64::MAX).map_err(&fail)?,
                chunks,
            });
        }
        Ok(Manifest {
            session_id,
            closed,
            incomplete,
            streams,
        })
    }

    /// `Ok(None)` when the recorder has not written a manifest yet.
    pub fn read(recording: &Path) -> Result<Option<Manifest>> {
        let path = recording.join("manifest.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // The recorder replaces the file whole; a half-visible file is a
        // reader that raced it, and the next read sees the whole one.
        Manifest::parse(&bytes)
            .map(Some)
            .map_err(|message| StreamError::new(Reason::Container, message))
    }

    pub fn stream(&self, number: u64) -> Option<&ManifestStream> {
        self.streams.iter().find(|stream| stream.stream == number)
    }
}

/// One chunk file as the reader last saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkMeta {
    pub number: u64,
    pub path: PathBuf,
    /// Index of its first word, from the header.
    pub first: u64,
    /// Words readable in it: the header's count, or what the file size says
    /// while the chunk is still written, and never more than the file holds.
    pub words: u64,
    /// The header's own count, 0 while the chunk is still written.
    pub header_words: u64,
    pub file_bytes: u64,
    /// The state of the file these were read from.
    pub stamp: Stamp,
    pub stream: u64,
    /// Why the header cannot be trusted, if so.
    pub damage: Option<String>,
}

pub fn parse_chunk(path: &Path, number: u64) -> std::io::Result<ChunkMeta> {
    let file = File::open(path)?;
    let stamp = Stamp::of(&file.metadata()?);
    let file_bytes = stamp.bytes;
    let mut meta = ChunkMeta {
        number,
        path: path.to_path_buf(),
        first: 0,
        words: 0,
        header_words: 0,
        file_bytes,
        stamp,
        stream: 0,
        damage: None,
    };
    if file_bytes < CHUNK_HEADER_BYTES {
        meta.damage = Some(format!(
            "{} no chunk header",
            plural(file_bytes, "byte holds", "bytes hold")
        ));
        return Ok(meta);
    }
    let mut header = [0u8; CHUNK_HEADER_BYTES as usize];
    file.read_exact_at(&mut header, 0)?;
    let word = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let half = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    if &header[..8] != CHUNK_MAGIC {
        meta.damage = Some("the magic is not REBCHNK1".into());
        return Ok(meta);
    }
    if half(8) != 1 {
        meta.damage = Some(format!("chunk version {} is not 1", half(8)));
        return Ok(meta);
    }
    if half(12) != 0 {
        meta.damage = Some(format!("codec {} is not 0 (plain words)", half(12)));
        return Ok(meta);
    }
    meta.stream = word(16);
    if word(24) != number {
        meta.damage = Some(format!(
            "the header says chunk {} but the file is named {number}",
            word(24)
        ));
        return Ok(meta);
    }
    meta.first = word(32);
    meta.header_words = word(40);
    let on_disk = (file_bytes - CHUNK_HEADER_BYTES) / 8;
    meta.words = if meta.header_words == 0 {
        on_disk
    } else {
        meta.header_words.min(on_disk)
    };
    if meta.header_words > on_disk {
        meta.damage = Some(format!(
            "the header says {} and the file holds {on_disk}",
            plural(meta.header_words, "word", "words")
        ));
    }
    Ok(meta)
}

/// What the reader last saw of a stream's chunk files, shared so a read does
/// not copy a table of thousands of chunks.
#[derive(PartialEq, Eq)]
pub struct Table {
    pub chunks: Vec<ChunkMeta>,
    /// Chunks that form the unbroken run from word 0, and its words.
    run: usize,
    words: u64,
}

/// An open chunk file, by number and inode: a file put in a chunk's place is
/// another file.
type OpenChunk = ((u64, u64), Arc<File>);

/// The chunks of one stream.
pub struct StreamFiles {
    dir: PathBuf,
    table: Mutex<Arc<Table>>,
    open: Mutex<Vec<OpenChunk>>,
    producer_gone: std::sync::atomic::AtomicBool,
    growing: std::sync::atomic::AtomicBool,
}

impl StreamFiles {
    pub fn open(dir: &Path) -> Result<Self> {
        let files = Self {
            dir: dir.to_path_buf(),
            table: Mutex::new(Arc::new(Table {
                chunks: Vec::new(),
                run: 0,
                words: 0,
            })),
            open: Mutex::new(Vec::new()),
            producer_gone: std::sync::atomic::AtomicBool::new(false),
            growing: std::sync::atomic::AtomicBool::new(true),
        };
        files.refresh()?;
        Ok(files)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Takes what the manifest says of the stream's end: whether its producer
    /// was killed, so its last word is judged by the reader, and whether words
    /// can still come. A stream no manifest speaks of may be one the recorder
    /// has just begun.
    pub fn set_state(&self, manifest: Option<&Manifest>, stream: u64) {
        let state = manifest
            .and_then(|m| m.stream(stream))
            .map(|entry| entry.state.as_str());
        let growing = state.is_none_or(|s| s == "writing") && !manifest.is_some_and(|m| m.closed);
        let order = std::sync::atomic::Ordering::Relaxed;
        self.producer_gone
            .store(state == Some("producer_gone"), order);
        self.growing.store(growing, order);
    }

    /// Looks at the directory again: new chunks, the words of the one still
    /// written, and chunks that are gone or not the file they were. A chunk
    /// whose header says it is finished is read again only when its file has
    /// another stamp, so this costs one `stat` for each.
    pub fn refresh(&self) -> Result<()> {
        let mut numbers = Vec::new();
        match std::fs::read_dir(&self.dir) {
            Ok(entries) => {
                for entry in entries {
                    let name = entry?.file_name();
                    let Some(name) = name.to_str() else { continue };
                    if let Some(stem) = name.strip_suffix(".rebr")
                        && let Some(number) = digits(stem)
                    {
                        numbers.push(number);
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        numbers.sort_unstable();
        numbers.dedup();
        let old = self.table.lock().unwrap().clone();
        let mut next = Vec::with_capacity(numbers.len());
        for number in numbers {
            let known = old
                .chunks
                .binary_search_by_key(&number, |chunk| chunk.number);
            let same = known.map(|at| &old.chunks[at]).ok().filter(|chunk| {
                chunk.header_words != 0
                    && std::fs::metadata(&chunk.path)
                        .is_ok_and(|metadata| Stamp::of(&metadata) == chunk.stamp)
            });
            next.push(match same {
                Some(chunk) => chunk.clone(),
                None => match parse_chunk(&self.dir.join(format!("{number}.rebr")), number) {
                    Ok(chunk) => chunk,
                    // Removed since the folder was listed.
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                },
            });
        }
        let (run, words) = contiguous(&next);
        let next = Table {
            chunks: next,
            run,
            words,
        };
        // The same table is kept as it was, so a reader sees by its address
        // that nothing changed.
        if next != *old {
            self.open.lock().unwrap().retain(|((number, inode), _)| {
                next.chunks
                    .iter()
                    .any(|chunk| (chunk.number, chunk.stamp.inode) == (*number, *inode))
            });
            *self.table.lock().unwrap() = Arc::new(next);
        }
        Ok(())
    }

    /// What was last seen of the files. The address changes when they do.
    pub fn table(&self) -> Arc<Table> {
        self.table.lock().unwrap().clone()
    }

    pub fn chunks(&self) -> Vec<ChunkMeta> {
        self.table.lock().unwrap().chunks.clone()
    }

    /// The words of the unbroken run of chunks from word 0: the part of the
    /// stream a reader can use as it is.
    pub fn contiguous_words(&self) -> u64 {
        self.table.lock().unwrap().words
    }

    fn file(&self, chunk: &ChunkMeta) -> Result<Arc<File>> {
        let key = (chunk.number, chunk.stamp.inode);
        let mut open = self.open.lock().unwrap();
        if let Some((_, file)) = open.iter().find(|(held, _)| *held == key) {
            return Ok(file.clone());
        }
        let file = Arc::new(File::open(&chunk.path)?);
        if open.len() == OPEN_FILES {
            open.remove(0);
        }
        open.push((key, file.clone()));
        Ok(file)
    }
}

/// Chunk count and word count of the run that starts at word 0 and has no
/// hole: each chunk must be the next number and start where the last ended.
fn contiguous(chunks: &[ChunkMeta]) -> (usize, u64) {
    let (mut count, mut end) = (0usize, 0u64);
    for chunk in chunks {
        if chunk.number != count as u64
            || chunk.first != end
            || (chunk.words == 0 && chunk.damage.is_some())
        {
            break;
        }
        // Only the last chunk of a stream may be short.
        let short = chunk.words < CHUNK_WORDS;
        end += chunk.words;
        count += 1;
        if short {
            break;
        }
    }
    (count, end)
}

impl WordSource for StreamFiles {
    fn last_word_untrusted(&self) -> bool {
        self.producer_gone
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    fn growing(&self) -> bool {
        self.growing.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn len(&self) -> u64 {
        // A reader asks again only when it reached the end it knew, so the
        // directory is looked at then and not before.
        let _ = self.refresh();
        self.contiguous_words()
    }

    fn read(&self, first: u64, out: &mut [u64]) -> Result<usize> {
        let table = self.table.lock().unwrap().clone();
        let (chunks, total) = (&table.chunks[..table.run], table.words);
        let mut done = 0usize;
        let mut at = first;
        while done < out.len() && at < total {
            let index = chunks.partition_point(|chunk| chunk.first + chunk.words <= at);
            let Some(chunk) = chunks.get(index) else {
                break;
            };
            let within = at - chunk.first;
            let n = ((chunk.words - within) as usize).min(out.len() - done);
            let mut bytes = vec![0u8; n * 8];
            let file = self.file(chunk)?;
            file.read_exact_at(&mut bytes, CHUNK_HEADER_BYTES + within * 8)
                .map_err(|error| {
                    StreamError::at_word(
                        Reason::Io,
                        at,
                        format!("{}: {error}", chunk.path.display()),
                    )
                })?;
            for (slot, raw) in out[done..done + n].iter_mut().zip(bytes.as_chunks::<8>().0) {
                *slot = u64::from_le_bytes(*raw);
            }
            done += n;
            at += n as u64;
        }
        Ok(done)
    }
}

/// The streams of one recording folder.
pub struct Recording {
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
    /// Why `manifest.json` cannot be read: it is damaged, or it is gone from a
    /// recording that was closed.
    pub manifest_error: Option<String>,
    /// Stream numbers found as folders, ascending.
    pub folders: Vec<u64>,
}

impl Recording {
    /// `None` when the session has no recording. A recording that was there and
    /// is not now, or lost its manifest, is one that cannot be read.
    pub fn open(session: &Path) -> Result<Option<Recording>> {
        let dir = session.join("recording");
        if !dir.is_dir() {
            return Ok(was_recorded(session).then(|| Recording {
                dir,
                manifest: None,
                manifest_error: Some(format!(
                    "the folder recording/ is gone, and {REPORT_FILE} says there was one"
                )),
                folders: Vec::new(),
            }));
        }
        let (manifest, manifest_error) = match Manifest::read(&dir) {
            Ok(None) if was_recorded(session) => (
                None,
                Some(format!(
                    "recording/manifest.json is gone, and {REPORT_FILE} read one"
                )),
            ),
            Ok(manifest) => (manifest, None),
            Err(error) if error.reason == Reason::Container => (None, Some(error.message)),
            Err(error) => return Err(error),
        };
        let mut folders = Vec::new();
        match std::fs::read_dir(dir.join("streams")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_type()?.is_dir()
                        && let Some(number) = entry.file_name().to_str().and_then(digits)
                    {
                        folders.push(number);
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        folders.sort_unstable();
        Ok(Some(Recording {
            dir,
            manifest,
            manifest_error,
            folders,
        }))
    }

    /// Every stream the manifest lists or a folder holds.
    pub fn stream_numbers(&self) -> Vec<u64> {
        let mut numbers = self.folders.clone();
        if let Some(manifest) = &self.manifest {
            numbers.extend(manifest.streams.iter().map(|stream| stream.stream));
        }
        numbers.sort_unstable();
        numbers.dedup();
        numbers
    }

    /// Stream folders the manifest does not list: the recorder knows no more
    /// of them than a name.
    pub fn unlisted(&self) -> Vec<u64> {
        let Some(manifest) = &self.manifest else {
            return Vec::new();
        };
        self.folders
            .iter()
            .copied()
            .filter(|n| manifest.stream(*n).is_none())
            .collect()
    }

    /// Folders the recorder made in advance, one for each thread that may still
    /// start: while it runs, a folder without a word that its manifest does not
    /// list is no stream yet. One a finished recording still has is unlisted.
    pub fn waiting(&self) -> Result<Vec<u64>> {
        if self.manifest_error.is_some() || self.manifest.as_ref().is_some_and(|m| m.closed) {
            return Ok(Vec::new());
        }
        let mut waiting = Vec::new();
        for number in &self.folders {
            let listed = self.manifest.as_ref().and_then(|m| m.stream(*number));
            let empty = |chunk: &ChunkMeta| chunk.words == 0 && chunk.damage.is_none();
            if listed.is_none() && self.files(*number)?.chunks().iter().all(empty) {
                waiting.push(*number);
            }
        }
        Ok(waiting)
    }

    pub fn files(&self, stream: u64) -> Result<StreamFiles> {
        let files = StreamFiles::open(&self.dir.join("streams").join(stream.to_string()))?;
        files.set_state(self.manifest.as_ref(), stream);
        Ok(files)
    }
}
