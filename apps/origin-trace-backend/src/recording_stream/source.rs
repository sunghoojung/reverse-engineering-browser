//! The stored files of a recording: the manifest, the chunks of each stream
//! and a bounded reader over them (`protocol/native-recording-stream-v1.md`,
//! "Stored files").
//!
//! Nothing here loads a stream. A reader asks for a range of words and gets
//! those words, so a stream of any length is read with a buffer the caller
//! sizes. A stream still being written is read the same way: its last chunk
//! is measured again whenever a reader reaches the end of what it knew.
use super::error::{Reason, Result, StreamError};
use serde::Deserialize;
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

#[derive(Debug, Deserialize, Clone)]
pub struct ManifestChunk {
    pub words: u64,
    #[serde(default)]
    pub sha256: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ManifestStream {
    pub stream: u64,
    #[serde(default)]
    pub process_id: u64,
    #[serde(default)]
    pub thread_id: u64,
    #[serde(default)]
    pub thread_kind: u32,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub words: u64,
    #[serde(default)]
    pub discarded_words: u64,
    #[serde(default)]
    pub chunks: Vec<ManifestChunk>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Manifest {
    pub schema: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub incomplete: Vec<Value>,
    #[serde(default)]
    pub streams: Vec<ManifestStream>,
}

impl Manifest {
    /// `None` when the recorder has not written a manifest yet.
    pub fn read(recording: &Path) -> Result<Option<Manifest>> {
        let path = recording.join("manifest.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // The recorder replaces the file whole; a half-visible file is a
        // reader that raced it, and the next read sees the whole one.
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| {
            StreamError::new(
                Reason::Container,
                format!("manifest.json is not a recording manifest: {error}"),
            )
        })?;
        if manifest.schema != MANIFEST_SCHEMA {
            return Err(StreamError::new(
                Reason::Container,
                format!(
                    "manifest schema {:?} is not {MANIFEST_SCHEMA}",
                    manifest.schema
                ),
            ));
        }
        Ok(Some(manifest))
    }
    pub fn stream(&self, number: u64) -> Option<&ManifestStream> {
        self.streams.iter().find(|stream| stream.stream == number)
    }
}

/// One chunk file as the reader last saw it.
#[derive(Clone, Debug)]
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
    pub stream: u64,
    /// Why the header cannot be trusted, if so.
    pub damage: Option<String>,
}

fn parse_chunk(path: &Path, number: u64) -> Result<ChunkMeta> {
    let file = File::open(path)?;
    let file_bytes = file.metadata()?.len();
    let mut meta = ChunkMeta {
        number,
        path: path.to_path_buf(),
        first: 0,
        words: 0,
        header_words: 0,
        file_bytes,
        stream: 0,
        damage: None,
    };
    if file_bytes < CHUNK_HEADER_BYTES {
        meta.damage = Some(format!("{file_bytes} bytes hold no chunk header"));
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
            "the header says {} words and the file holds {on_disk}",
            meta.header_words
        ));
    }
    Ok(meta)
}

/// What the reader last saw of a stream's chunk files, shared so a read does
/// not copy a table of thousands of chunks.
struct Table {
    chunks: Vec<ChunkMeta>,
    /// Chunks that form the unbroken run from word 0, and its words.
    run: usize,
    words: u64,
}

/// The chunks of one stream.
pub struct StreamFiles {
    dir: PathBuf,
    table: Mutex<Arc<Table>>,
    open: Mutex<Vec<(u64, Arc<File>)>>,
    producer_gone: std::sync::atomic::AtomicBool,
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
        };
        files.refresh()?;
        Ok(files)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Says the producer was killed, so its last word is judged by the reader.
    pub fn set_producer_gone(&self, gone: bool) {
        self.producer_gone
            .store(gone, std::sync::atomic::Ordering::Relaxed);
    }

    /// Looks at the directory again: new chunks, and the words of the one
    /// still written. A chunk whose header says it is finished is not read
    /// twice.
    pub fn refresh(&self) -> Result<()> {
        let mut numbers = Vec::new();
        match std::fs::read_dir(&self.dir) {
            Ok(entries) => {
                for entry in entries {
                    let name = entry?.file_name();
                    let Some(name) = name.to_str() else { continue };
                    if let Some(stem) = name.strip_suffix(".rebr")
                        && let Ok(number) = stem.parse::<u64>()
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
            match known.map(|at| &old.chunks[at]) {
                Ok(chunk) if chunk.header_words != 0 && chunk.damage.is_none() => {
                    next.push(chunk.clone())
                }
                _ => next.push(parse_chunk(
                    &self.dir.join(format!("{number}.rebr")),
                    number,
                )?),
            }
        }
        let (run, words) = contiguous(&next);
        *self.table.lock().unwrap() = Arc::new(Table {
            chunks: next,
            run,
            words,
        });
        Ok(())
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
        let mut open = self.open.lock().unwrap();
        if let Some((_, file)) = open.iter().find(|(number, _)| *number == chunk.number) {
            return Ok(file.clone());
        }
        let file = Arc::new(File::open(&chunk.path)?);
        if open.len() == OPEN_FILES {
            open.remove(0);
        }
        open.push((chunk.number, file.clone()));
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
            for (slot, raw) in out[done..done + n].iter_mut().zip(bytes.chunks_exact(8)) {
                *slot = u64::from_le_bytes(raw.try_into().unwrap());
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
    /// Stream numbers found as folders, ascending.
    pub folders: Vec<u64>,
}

impl Recording {
    /// `None` when the session folder has no recording folder.
    pub fn open(session: &Path) -> Result<Option<Recording>> {
        let dir = session.join("recording");
        if !dir.is_dir() {
            return Ok(None);
        }
        let manifest = Manifest::read(&dir)?;
        let mut folders = Vec::new();
        match std::fs::read_dir(dir.join("streams")) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_type()?.is_dir()
                        && let Some(number) =
                            entry.file_name().to_str().and_then(|n| n.parse().ok())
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

    pub fn files(&self, stream: u64) -> Result<StreamFiles> {
        let files = StreamFiles::open(&self.dir.join("streams").join(stream.to_string()))?;
        let gone = self
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.stream(stream))
            .is_some_and(|entry| entry.state == "producer_gone");
        files.set_producer_gone(gone);
        Ok(files)
    }
}
