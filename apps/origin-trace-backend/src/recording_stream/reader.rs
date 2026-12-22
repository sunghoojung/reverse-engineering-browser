//! One stream of a recording, opened for reading: its chunk files, its
//! index, and the code cache shared by every walk over it.
//!
//! A reader holds no stream words. Every query starts a walker at a
//! checkpoint and takes only the words it needs, so the memory a query uses
//! does not depend on how long the stream is.
use super::{
    build::{self, BuildReport},
    code_cache::CodeCache,
    error::{Reason, Result, StreamError},
    index::{Checkpoint, Index},
    registry::Registry,
    source::{Manifest, ManifestStream, Recording, StreamFiles, WordSource},
    verify::{self, CoverageBits, RecordingFacts, Verdict},
    walk::{Snapshot, Walker},
    words::{VERSION_INPUTS, Word, classify, kind},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

/// Where the index of a stream lives: beside the recording, never inside it,
/// so `capture clear` and evidence packages can name the one folder.
pub fn index_path(session: &Path, stream: u64) -> PathBuf {
    session
        .join("recording-index")
        .join(format!("{stream}.sqlite"))
}

#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    /// Words the stream holds that a reader can use.
    pub words: u64,
    /// Words the index covers.
    pub indexed_words: u64,
    pub indexed_steps: u64,
    pub checkpoints: u64,
    /// The index covers every word the stream holds now, or every one before
    /// `error`: it will not grow.
    pub complete: bool,
    /// Why the decoder stopped, when the stream cannot be read further.
    pub error: Option<Damage>,
}

/// The first place a stream cannot be read, and the reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Damage {
    pub reason: &'static str,
    pub word: Option<u64>,
    pub bits: Option<u32>,
    pub message: String,
}

/// The index of a stream at one moment, with what goes with it. An answer that
/// reads it more than once reads one of these, so that its parts agree.
pub struct Indexed {
    pub index: Index,
    pub reg: Arc<Registry>,
    pub progress: Progress,
    /// Words could still come at that moment, so the code after the last one
    /// may not have run.
    pub growing: bool,
}

impl Indexed {
    /// The checkpoint to start from for a place in the stream, or for a step
    /// number.
    pub fn start_for(&self, place: Place) -> Result<Checkpoint> {
        start_in(&self.index, place)
    }
}

fn start_in(index: &Index, place: Place) -> Result<Checkpoint> {
    let found = match place {
        Place::Word(word) => index.checkpoint_before_word(word)?,
        Place::Step(step) => index.checkpoint_before_step(step)?,
    };
    found.ok_or_else(|| {
        StreamError::new(
            Reason::Index,
            "the index holds no checkpoint yet; ask again when it has begun",
        )
    })
}

/// What tells one state of an index from another: its checkpoints and where
/// the last one stands.
type State = (u64, u64, u64);

fn state_of(index: &Index) -> Result<State> {
    let last = index.last_checkpoint()?;
    Ok((
        index.checkpoint_count()?,
        last.as_ref().map_or(0, Checkpoint::word),
        last.as_ref().map_or(0, Checkpoint::step),
    ))
}

/// What a stream's reader last learned of its recording folder: the recorder
/// replaces the manifest whole while the stream is written.
#[derive(Clone, Default)]
struct Facts {
    manifest: Option<Manifest>,
    manifest_error: Option<String>,
    unlisted: Vec<u64>,
}

impl Facts {
    fn of(recording: &Recording) -> Self {
        Self {
            manifest: recording.manifest.clone(),
            manifest_error: recording.manifest_error.clone(),
            unlisted: recording.unlisted(),
        }
    }
}

/// Words at the start of a stream whose hash tells which stream an index was
/// built from, and words before the last checkpoint that tell where it stood.
const HEAD_WORDS: u64 = 4096;
const TAIL_WORDS: u64 = 64;

pub struct StreamReader {
    pub number: u64,
    pub files: StreamFiles,
    pub codes: Arc<CodeCache>,
    index: Mutex<Index>,
    index_file: PathBuf,
    session: PathBuf,
    facts: Mutex<Facts>,
    registry: Mutex<Option<(State, Arc<Registry>)>>,
    /// The texts of the scripts last asked about (`script_text`).
    pub(super) scripts: Mutex<Vec<(u64, Arc<super::script_text::ScriptText>)>>,
    /// Words between checkpoints; tests make it small.
    interval: std::sync::atomic::AtomicU64,
}

impl StreamReader {
    pub fn open(
        recording: &Recording,
        session: &Path,
        number: u64,
        codes: Arc<CodeCache>,
    ) -> Result<Self> {
        Self::open_at(recording, number, &index_path(session, number), codes)
    }

    pub fn open_at(
        recording: &Recording,
        number: u64,
        index: &Path,
        codes: Arc<CodeCache>,
    ) -> Result<Self> {
        let files = recording.files(number)?;
        let reader = Self {
            number,
            files,
            codes,
            index: Mutex::new(Index::open(index)?),
            index_file: index.to_path_buf(),
            session: recording
                .dir
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf),
            facts: Mutex::new(Facts::of(recording)),
            registry: Mutex::new(None),
            scripts: Mutex::new(Vec::new()),
            interval: std::sync::atomic::AtomicU64::new(super::index::CHECKPOINT_WORDS),
        };
        reader.check_identity()?;
        Ok(reader)
    }

    /// The hash of `count` words from `first`, or `None` when the stream
    /// holds fewer.
    fn hash_words(&self, first: u64, count: u64) -> Result<Option<String>> {
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u64; 4096.min(count.max(1) as usize)];
        let (mut at, end) = (first, first + count);
        while at < end {
            let want = ((end - at) as usize).min(buffer.len());
            let got = self.files.read(at, &mut buffer[..want])?;
            if got == 0 {
                return Ok(None);
            }
            for word in &buffer[..got] {
                hasher.update(word.to_le_bytes());
            }
            at += got as u64;
        }
        Ok(Some(
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        ))
    }

    /// Who the manifest says the stream is, so that an index of one
    /// recording is never taken for another's.
    fn who(&self) -> String {
        let facts = self.facts.lock().unwrap();
        facts
            .manifest
            .as_ref()
            .and_then(|m| m.stream(self.number).map(|e| (m, e)))
            .map_or_else(String::new, |(m, e)| {
                format!(
                    "{}/{}/{}/{}",
                    m.session_id, e.stream, e.process_id, e.thread_id
                )
            })
    }

    /// A hash of the chunk digests the manifest lists for the first chunks:
    /// with `exactly` that many (none when the manifest lists fewer or one
    /// lacks a digest), otherwise those that end within `upto` words and have
    /// a digest. The digest of a closed chunk is the recorder's own word for
    /// its contents, so two streams that share it hold the same words there.
    fn chunk_identity(&self, upto: u64, exactly: Option<usize>) -> Option<(usize, String)> {
        let entry = self.entry()?;
        let mut hasher = Sha256::new();
        let (mut end, mut taken) = (0u64, 0usize);
        for chunk in &entry.chunks {
            if exactly.is_some_and(|n| taken == n) {
                break;
            }
            end += chunk.words;
            let digest = chunk.sha256.as_deref();
            if exactly.is_none() && (end > upto || digest.is_none()) {
                break;
            }
            hasher.update(format!(
                "{}:{}\n",
                chunk.words,
                digest?.to_ascii_lowercase()
            ));
            taken += 1;
        }
        if exactly.is_some_and(|n| taken < n) {
            return None;
        }
        Some((
            taken,
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        ))
    }

    /// Whether the index was built from this stream: the manifest's name for
    /// it, the words at its start, the words before its last checkpoint, and
    /// that the stream has not got shorter. An index that fails any of them
    /// is thrown away and built again, never trusted.
    fn check_identity(&self) -> Result<()> {
        let mut index = self.index.lock().unwrap();
        let held = index.last_checkpoint()?.is_some();
        if !held {
            return Ok(());
        }
        let now = self.who();
        let who = index.meta_text("ident_who")?.unwrap_or_default();
        let mut stale = !now.is_empty() && !who.is_empty() && now != who;
        let len = self.files.len();
        if !stale && let Some(head) = index.meta_text("ident_head")? {
            let mut parts = head.splitn(2, ':');
            let n: u64 = parts
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(u64::MAX);
            let hash = parts.next().unwrap_or("");
            stale = n > len || self.hash_words(0, n)?.as_deref() != Some(hash);
        } else if !stale {
            stale = true;
        }
        if !stale && let Some(tail) = index.meta_text("ident_tail")? {
            let mut parts = tail.splitn(3, ':');
            let word: u64 = parts
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(u64::MAX);
            let n: u64 = parts
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(u64::MAX);
            let hash = parts.next().unwrap_or("");
            stale =
                word > len || n > word || self.hash_words(word - n, n)?.as_deref() != Some(hash);
        } else if !stale {
            stale = true;
        }
        if !stale && let Some(chunks) = index.meta_text("ident_chunks")? {
            let mut parts = chunks.splitn(2, ':');
            let n: usize = parts
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(usize::MAX);
            let hash = parts.next().unwrap_or("");
            if n > 0 {
                stale = self
                    .chunk_identity(0, Some(n))
                    .is_none_or(|(_, h)| h != hash);
            }
        } else if !stale {
            stale = true;
        }
        if !stale
            && index
                .meta_int("len_at_end")?
                .is_some_and(|l| l as u64 > len)
        {
            stale = true;
        }
        if stale {
            index.wipe()?;
            *self.registry.lock().unwrap() = None;
            self.scripts.lock().unwrap().clear();
        }
        Ok(())
    }

    /// Remembers what the index was built from, as `check_identity` asks.
    fn store_identity(&self, index: &Index, indexed: u64) -> Result<()> {
        let len = self.files.len();
        let head = len.min(HEAD_WORDS);
        if let Some(hash) = self.hash_words(0, head)? {
            index.set_meta_text("ident_head", &format!("{head}:{hash}"))?;
        }
        let tail = indexed.min(TAIL_WORDS);
        if indexed <= len
            && let Some(hash) = self.hash_words(indexed - tail, tail)?
        {
            index.set_meta_text("ident_tail", &format!("{indexed}:{tail}:{hash}"))?;
        }
        let (n, hash) = self.chunk_identity(indexed, None).unwrap_or_default();
        index.set_meta_text("ident_chunks", &format!("{n}:{hash}"))?;
        index.set_meta_text("ident_who", &self.who())
    }

    /// Sets the words between checkpoints for later builds.
    pub fn set_checkpoint_interval(&self, words: u64) {
        self.interval
            .store(words.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// Reads the manifest and the folder again, as the recorder may have
    /// replaced the manifest.
    pub fn refresh_manifest(&self) -> Result<()> {
        let recording = Recording::open(&self.session)?.ok_or_else(|| {
            StreamError::new(Reason::Container, "the session has no recording folder now")
        })?;
        let facts = Facts::of(&recording);
        self.files.set_state(facts.manifest.as_ref(), self.number);
        *self.facts.lock().unwrap() = facts;
        Ok(())
    }

    pub fn entry(&self) -> Option<ManifestStream> {
        self.facts
            .lock()
            .unwrap()
            .manifest
            .as_ref()
            .and_then(|m| m.stream(self.number))
            .cloned()
    }

    /// The manifest's state for the stream, or `unlisted`.
    pub fn state(&self) -> String {
        self.entry()
            .map_or_else(|| "unlisted".to_string(), |entry| entry.state)
    }

    /// Whether the stream's files can still grow.
    pub fn is_final(&self) -> bool {
        let facts = self.facts.lock().unwrap();
        facts.manifest.as_ref().is_some_and(|m| {
            m.closed && m.stream(self.number).is_some_and(|e| e.state != "writing")
        })
    }

    pub fn with_index<T>(&self, f: impl FnOnce(&mut Index) -> Result<T>) -> Result<T> {
        f(&mut self.index.lock().unwrap())
    }

    /// Walks the stream and indexes it, for at most `budget`. Safe to call
    /// again and again: it goes on from the last checkpoint.
    pub fn build(&self, budget: Option<Duration>) -> Result<BuildReport> {
        self.refresh_manifest()?;
        self.files.refresh()?;
        self.check_identity()?;
        let mut index = self.index.lock().unwrap();
        let interval = self.interval.load(std::sync::atomic::Ordering::Relaxed);
        let report = build::build_every(&self.files, &self.codes, &mut index, budget, interval)?;
        self.store_identity(&index, report.indexed.word)?;
        *self.registry.lock().unwrap() = None;
        Ok(report)
    }

    /// The registry as the index holds it, loaded again when the index grew.
    pub fn registry(&self) -> Result<Arc<Registry>> {
        let index = self.index.lock().unwrap();
        self.registry_in(&index)
    }

    fn registry_in(&self, index: &Index) -> Result<Arc<Registry>> {
        let state = state_of(index)?;
        let mut cached = self.registry.lock().unwrap();
        if let Some((s, reg)) = cached.as_ref()
            && *s == state
        {
            return Ok(reg.clone());
        }
        let reg = Arc::new(index.load_registry()?);
        *cached = Some((state, reg.clone()));
        Ok(reg)
    }

    /// The index as it is now, without waiting for the builder.
    pub fn indexed(&self) -> Result<Indexed> {
        let growing = self.files.growing();
        let index = Index::snapshot(&self.index_file)?;
        Ok(Indexed {
            growing,
            reg: self.registry_in(&index)?,
            progress: self.progress_in(&index)?,
            index,
        })
    }

    pub fn progress(&self) -> Result<Progress> {
        let index = self.index.lock().unwrap();
        self.progress_in(&index)
    }

    fn progress_in(&self, index: &Index) -> Result<Progress> {
        let words = self.files.len();
        let last = index.last_checkpoint()?;
        let report = build::report(index)?;
        let indexed = last.as_ref().map_or(0, |c| c.snapshot.pos.word);
        Ok(Progress {
            words,
            indexed_words: indexed,
            indexed_steps: last.as_ref().map_or(0, |c| c.snapshot.step),
            checkpoints: index.checkpoint_count()?,
            complete: report.error.is_some() || (report.reached_end && report.words_read >= words),
            error: report.error.map(|e| Damage {
                reason: e.reason.name(),
                word: e.pos.map(|p| p.word),
                bits: e.pos.map(|p| p.bits),
                message: e.message,
            }),
        })
    }

    /// A walker that starts where `checkpoint` stands.
    pub fn walker_at<'a>(&'a self, checkpoint: &Checkpoint) -> Result<Walker<'a>> {
        let reg = self.registry()?;
        Walker::resume(&self.files, &self.codes, reg, &checkpoint.snapshot)
    }

    /// A walker at the start of the stream.
    pub fn walker_start<'a>(&'a self) -> Result<Walker<'a>> {
        let snapshot = Snapshot::start();
        let reg = self.registry()?;
        // The registry of the index may be ahead of word 0: its applied
        // records are not applied twice.
        Walker::resume(&self.files, &self.codes, reg, &snapshot)
    }

    /// The checkpoint to start from for a place in the stream, or for a step
    /// number.
    pub fn start_for(&self, place: Place) -> Result<Checkpoint> {
        start_in(&self.index.lock().unwrap(), place)
    }

    /// The verdict, built after indexing for up to `budget`.
    pub fn verdict(&self, budget: Option<Duration>) -> Result<Verdict> {
        let report = if budget == Some(Duration::ZERO) {
            self.refresh_manifest()?;
            self.files.refresh()?;
            let index = self.index.lock().unwrap();
            build::report(&index)?
        } else {
            self.build(budget)?
        };
        let chunks = self.files.chunks();
        let words = self.files.contiguous_words();
        let facts = self.facts.lock().unwrap().clone();
        let entry = facts
            .manifest
            .as_ref()
            .and_then(|m| m.stream(self.number))
            .cloned();
        let state = entry
            .as_ref()
            .map_or_else(|| "unlisted".to_string(), |e| e.state.clone());
        let index = self.index.lock().unwrap();
        let recording = RecordingFacts {
            manifest: facts.manifest.as_ref(),
            manifest_error: facts.manifest_error.as_deref(),
            unlisted: &facts.unlisted,
        };
        let (one, two) = verify::check_container(&recording, entry.as_ref(), &chunks, Some(&index));
        let begin = index.begin()?;
        let light = begin.is_some_and(|b| b.light);
        let mut coverage = begin.map(|b| CoverageBits::new(b.coverage));
        // From the first `js_uncovered` the stream does not describe all the
        // JavaScript that ran, whatever `stream_begin` claimed.
        // A script V8 had no text for is the same: its code ran, and the
        // recording cannot say what it was.
        if let (Some(c), true) = (
            coverage.as_mut(),
            report.uncovered.is_some() || report.no_text.is_some(),
        ) {
            c.javascript = false;
            c.bits &= !1;
        }
        // An index that has not seen every word the stream holds now says
        // nothing about the words after it.
        let fresh = report.len_at_end >= words;
        let [three, four, five] =
            verify::check_walk(&report, coverage, light, &state, words, fresh);
        Ok(verify::assemble(
            self.number,
            state,
            facts.manifest.as_ref().is_some_and(|m| m.closed),
            words,
            vec![one, two, three, four, five],
            coverage.map(|coverage| verify::Opening { coverage, light }),
            Some(&report),
        ))
    }

    /// Refuses a light stream, which holds the outside inputs and no step. An
    /// answer with no steps in it would read as a thread that did nothing. The
    /// first word decides, so this does not wait for an index; a stream that
    /// has no word yet is not refused.
    pub fn expect_steps(&self) -> Result<()> {
        self.files.refresh()?;
        let mut first = [0u64];
        if self.files.read(0, &mut first)? == 0 {
            return Ok(());
        }
        if let Word::Header(h) = classify(first[0])
            && h.kind == kind::STREAM_BEGIN
            && h.payload == VERSION_INPUTS
        {
            return Err(StreamError::new(
                Reason::StepsNotRecorded,
                format!(
                    "stream {} is a light recording: it holds what came in from outside the page's code and none of the steps. To get the steps, replay it in the same browser build with full recording on, and read the recording that replay writes",
                    self.number
                ),
            ));
        }
        Ok(())
    }

    /// Number of words the stream holds that a reader can use.
    pub fn words(&self) -> u64 {
        self.files.len()
    }
}

/// A place in a stream, by word or by step number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Word(u64),
    Step(u64),
}

/// The streams of a session folder with their manifest entries.
pub fn list(session: &Path) -> Result<Option<(Recording, Vec<u64>)>> {
    let Some(recording) = Recording::open(session)? else {
        return Ok(None);
    };
    let numbers = recording.stream_numbers();
    Ok(Some((recording, numbers)))
}
