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
    source::{ManifestStream, Recording, StreamFiles, WordSource},
    verify::{self, CoverageBits, Verdict},
    walk::{Snapshot, Walker},
    words::Pos,
};
use serde::Serialize;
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
    /// The index covers every word the stream holds now.
    pub complete: bool,
}

pub struct StreamReader {
    pub number: u64,
    pub files: StreamFiles,
    pub codes: Arc<CodeCache>,
    index: Mutex<Index>,
    session: PathBuf,
    /// The manifest as it was last read: the recorder replaces it whole while
    /// the stream is written.
    manifest: Mutex<Option<super::source::Manifest>>,
    registry: Mutex<Option<(u64, Arc<Registry>)>>,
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
        Ok(Self {
            number,
            files,
            codes,
            index: Mutex::new(Index::open(index)?),
            session: recording
                .dir
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf),
            manifest: Mutex::new(recording.manifest.clone()),
            registry: Mutex::new(None),
            interval: std::sync::atomic::AtomicU64::new(super::index::CHECKPOINT_WORDS),
        })
    }

    /// Sets the words between checkpoints for later builds.
    pub fn set_checkpoint_interval(&self, words: u64) {
        self.interval
            .store(words.max(1), std::sync::atomic::Ordering::Relaxed);
    }

    /// Reads the manifest again, as the recorder may have replaced it.
    pub fn refresh_manifest(&self) -> Result<()> {
        let fresh = super::source::Manifest::read(&self.session.join("recording"))?;
        let gone = fresh
            .as_ref()
            .and_then(|m| m.stream(self.number))
            .is_some_and(|entry| entry.state == "producer_gone");
        self.files.set_producer_gone(gone);
        *self.manifest.lock().unwrap() = fresh;
        Ok(())
    }

    pub fn entry(&self) -> Option<ManifestStream> {
        self.manifest
            .lock()
            .unwrap()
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
        let manifest = self.manifest.lock().unwrap();
        manifest.as_ref().is_some_and(|m| {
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
        let mut index = self.index.lock().unwrap();
        let interval = self.interval.load(std::sync::atomic::Ordering::Relaxed);
        let report = build::build_every(&self.files, &self.codes, &mut index, budget, interval)?;
        *self.registry.lock().unwrap() = None;
        Ok(report)
    }

    /// The registry as the index holds it, loaded again when the index grew.
    pub fn registry(&self) -> Result<Arc<Registry>> {
        let index = self.index.lock().unwrap();
        let version = index.checkpoint_count()?;
        let mut cached = self.registry.lock().unwrap();
        if let Some((v, reg)) = cached.as_ref()
            && *v == version
        {
            return Ok(reg.clone());
        }
        let reg = Arc::new(index.load_registry()?);
        *cached = Some((version, reg.clone()));
        Ok(reg)
    }

    pub fn progress(&self) -> Result<Progress> {
        let words = self.files.len();
        let index = self.index.lock().unwrap();
        let last = index.last_checkpoint()?;
        let report = build::report(&index)?;
        let indexed = last.as_ref().map_or(0, |c| c.snapshot.pos.word);
        Ok(Progress {
            words,
            indexed_words: indexed,
            indexed_steps: last.as_ref().map_or(0, |c| c.snapshot.step),
            checkpoints: index.checkpoint_count()?,
            complete: report.error.is_some() || (report.reached_end && report.words_read >= words),
        })
    }

    /// A walker that starts where `checkpoint` stands.
    pub fn walker_at<'a>(&'a self, checkpoint: &Checkpoint) -> Result<Walker<'a>> {
        let reg = self.registry()?;
        Walker::resume(&self.files, &self.codes, reg, &checkpoint.snapshot)
    }

    /// A walker at the start of the stream.
    pub fn walker_start<'a>(&'a self) -> Result<Walker<'a>> {
        let snapshot = Snapshot {
            pos: Pos::new(0, 0),
            step: 0,
            last_realm: 0,
            realm_named: false,
            ambiguous_callers: 0,
            ended: None,
            frames: Vec::new(),
        };
        let reg = self.registry()?;
        // The registry of the index may be ahead of word 0: its applied
        // records are not applied twice.
        Walker::resume(&self.files, &self.codes, reg, &snapshot)
    }

    /// The checkpoint to start from for a place in the stream, or for a step
    /// number.
    pub fn start_for(&self, place: Place) -> Result<Checkpoint> {
        let index = self.index.lock().unwrap();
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
        let manifest = self.manifest.lock().unwrap().clone();
        let entry = manifest
            .as_ref()
            .and_then(|m| m.stream(self.number))
            .cloned();
        let state = entry
            .as_ref()
            .map_or_else(|| "unlisted".to_string(), |e| e.state.clone());
        let index = self.index.lock().unwrap();
        let (one, two) =
            verify::check_container(manifest.as_ref(), entry.as_ref(), &chunks, Some(&index));
        let coverage = index.begin()?.map(|b| CoverageBits::new(b.coverage));
        let [three, four, five] = verify::check_walk(&report, coverage, &state, words);
        Ok(verify::assemble(
            self.number,
            state,
            manifest.as_ref().is_some_and(|m| m.closed),
            words,
            vec![one, two, three, four, five],
            coverage,
            Some(&report),
        ))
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
