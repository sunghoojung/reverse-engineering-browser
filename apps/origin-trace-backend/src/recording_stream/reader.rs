//! One stream of a recording, opened for reading: its chunk files, its
//! index, and the code cache shared by every walk over it.
//!
//! A reader holds no stream words. Every query starts a walker at a
//! checkpoint and takes only the words it needs, so the memory a query uses
//! does not depend on how long the stream is.
use super::{
    build::{self, BuildReport},
    chunk_check::{self, Digests, Known, Words},
    code_cache::CodeCache,
    error::{Reason, Result, StreamError},
    index::{Checkpoint, Home, Index},
    registry::Registry,
    source::{ChunkMeta, Manifest, ManifestStream, Recording, StreamFiles, Table, WordSource},
    verify::{self, CoverageBits, RecordingFacts, Verdict},
    walk::{Snapshot, Walker},
    words::{Word, classify, is_light, kind},
};
use crate::index_db;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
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
    /// Why the decoder stopped, when the stream cannot be read further, or what
    /// is wrong with its files, when that comes first.
    pub error: Option<Damage>,
    /// Why the index is not beside the recording, when it is not: a folder
    /// nobody can write, or a full disk. It is then lost when the backend
    /// stops, and nothing else changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persist_error: Option<String>,
}

/// The first place a stream cannot be read or is not what was recorded, and
/// the reason: `container` for a file that is missing, cut or changed.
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
    /// Nothing more can come: the index will not grow, and neither will the
    /// stream unless the decoder stopped in it. What is not there now is not
    /// in the recording.
    pub fn settled(&self) -> bool {
        self.progress.complete && (!self.growing || self.progress.error.is_some())
    }

    /// The checkpoint to start from for a place in the stream, or for a step
    /// number.
    pub fn start_for(&self, place: Place) -> Result<Checkpoint> {
        start_in(&self.index, place)
    }
}

/// Where to start for `place`. An index that holds no checkpoint, because it was
/// not begun or no file of the stream is left to begin it with, gives the start
/// of the stream: that place needs none.
fn start_in(index: &Index, place: Place) -> Result<Checkpoint> {
    let found = match place {
        Place::Word(word) => index.checkpoint_before_word(word)?,
        Place::Step(step) => index.checkpoint_before_step(step)?,
    };
    Ok(found.unwrap_or_else(|| Checkpoint {
        snapshot: Snapshot::start(),
    }))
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

/// How long one request about steps hashes files that changed since the index
/// was built from them. What is left is hashed when the request comes again.
const REQUEST_HASHING: Duration = Duration::from_secs(1);

/// The files and the manifest entry an index was compared with.
type Compared = (Arc<Table>, Option<ManifestStream>);

/// What comparing the files with what is remembered of them left.
#[derive(Default)]
struct Look {
    /// Chunks whose digest is still to be taken.
    left: u64,
    /// The index described other words, so it was emptied.
    wiped: bool,
}

/// Where the index was when it was last looked at, and `index_db::suspected`
/// then: an answer that finds the same count opens it without waiting for the
/// builder.
#[derive(Clone, Default)]
struct Seen {
    suspected: u64,
    home: Home,
}

pub struct StreamReader {
    pub number: u64,
    pub files: StreamFiles,
    pub codes: Arc<CodeCache>,
    /// Taken with `held`.
    index: Mutex<Index>,
    seen: Mutex<Seen>,
    /// How many times the index became another database.
    replaced: AtomicU64,
    session: PathBuf,
    facts: Mutex<Facts>,
    registry: Mutex<Option<(State, Arc<Registry>)>>,
    /// What the index was last found to describe, and the files whose digests
    /// were all taken. A request that finds the same files compares nothing.
    compared: Mutex<Option<Compared>>,
    hashed: Mutex<Option<Arc<Table>>>,
    /// Chunk files that could not be read when they were last looked at.
    unread: Mutex<HashMap<u64, String>>,
    /// The texts of the scripts last asked about (`script_text`).
    pub(super) scripts: Mutex<Vec<(u64, Arc<super::script_text::ScriptText>)>>,
    /// Words between checkpoints; tests make it small.
    interval: AtomicU64,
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
        let suspected = index_db::suspected();
        let index = Index::open(index)?;
        let home = index.home();
        let reader = Self {
            number,
            files,
            codes,
            index: Mutex::new(index),
            seen: Mutex::new(Seen { suspected, home }),
            replaced: AtomicU64::new(0),
            session: recording
                .dir
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf),
            facts: Mutex::new(Facts::of(recording)),
            registry: Mutex::new(None),
            compared: Mutex::new(None),
            hashed: Mutex::new(None),
            unread: Mutex::new(HashMap::new()),
            scripts: Mutex::new(Vec::new()),
            interval: AtomicU64::new(super::index::CHECKPOINT_WORDS),
        };
        index_db::again(|| reader.compare_files(Some(Instant::now() + REQUEST_HASHING), false))?;
        Ok(reader)
    }

    /// The folder that holds the recording.
    pub fn session(&self) -> &Path {
        &self.session
    }

    /// The index, for the use that follows. One that an error since the last
    /// use shows to be damaged was built again by then, and one that can hold
    /// no more moved elsewhere; what was remembered of the one before is gone.
    fn held(&self) -> Result<MutexGuard<'_, Index>> {
        let mut index = self.index.lock().unwrap();
        let suspected = index_db::suspected();
        if index.trust()? {
            *self.registry.lock().unwrap() = None;
            self.scripts.lock().unwrap().clear();
            *self.compared.lock().unwrap() = None;
            *self.hashed.lock().unwrap() = None;
            self.replaced.fetch_add(1, Ordering::Release);
            self.seen.lock().unwrap().home = index.home();
        }
        self.seen.lock().unwrap().suspected = suspected;
        Ok(index)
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
    /// it, the words at its start, the words before its last checkpoint, that
    /// the stream has not got shorter, and that one read to its end is as long
    /// as it was. An index that fails any of them is thrown away and built
    /// again, never trusted.
    fn check_identity(&self) -> Result<()> {
        let mut index = self.held()?;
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
        // A stream that can grow no more was read to its end or to where its
        // files ended. Files that came back since are read again whole.
        if !stale
            && index
                .meta_int("final_len")?
                .is_some_and(|l| l as u64 != len)
        {
            stale = true;
        }
        if stale {
            index.writing(Index::wipe)?;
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
        if !self.files.growing() {
            index.set_meta_int("final_len", len as i64)?;
        }
        index.set_meta_text("ident_who", &self.who())
    }

    /// Compares the index and the remembered digests with the files as they
    /// are now. A chunk whose file changed since the index was read from it is
    /// hashed again: when it holds the recorded words, and held them before, the
    /// index stays; in every other case the index is thrown away, because it
    /// describes words that are not there. With `every`, chunks whose digest
    /// was never taken are hashed too. It hashes until `until`, and one chunk
    /// (16 MiB at most) in any case, so asking again always gets further.
    fn compare_files(&self, until: Option<Instant>, every: bool) -> Result<Look> {
        let now: Compared = (self.files.table(), self.entry());
        let replaced = self.replaced.load(Ordering::Acquire);
        let mut look = Look::default();
        let same = self
            .compared
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(table, entry)| Arc::ptr_eq(table, &now.0) && *entry == now.1);
        if same && !every {
            return Ok(look);
        }
        self.check_identity()?;
        let known = self.with_index(|index| chunk_check::known(index))?;
        let mut unread = HashMap::new();
        let mut hashed = false;
        for chunk in now.0.chunks.iter().filter(|chunk| chunk.header_words != 0) {
            let held = known.get(&chunk.number);
            let expected = now.1.as_ref().and_then(|entry| {
                let listed = entry.chunks.get(chunk.number as usize)?;
                let digest = listed.sha256.as_deref()?;
                (chunk.damage.is_none() && listed.words == chunk.words).then_some(digest)
            });
            if !digest_is_open(held, chunk, expected, every) {
                continue;
            }
            let (words, stamp) = match expected {
                None => (Words::Read, chunk.stamp),
                Some(_) if hashed && until.is_some_and(|until| Instant::now() >= until) => {
                    look.left += 1;
                    continue;
                }
                Some(expected) => {
                    hashed = true;
                    match chunk_check::hash(&chunk.path, chunk.words) {
                        Err(error) => {
                            unread.insert(chunk.number, error.to_string());
                            continue;
                        }
                        Ok((_, stamp)) if stamp != chunk.stamp => {
                            // It changed since the folder was looked at.
                            self.files.refresh()?;
                            look.left += 1;
                            continue;
                        }
                        Ok((digest, stamp)) if digest.eq_ignore_ascii_case(expected) => {
                            (Words::Match, stamp)
                        }
                        Ok((_, stamp)) => (Words::Differ, stamp),
                    }
                }
            };
            let digest = expected.unwrap_or_default().to_ascii_lowercase();
            let describes = match held {
                None => words == Words::Match,
                Some(held) => {
                    held.is_of(chunk)
                        || held.is_copied_to(chunk)
                        || (words == Words::Match
                            && held.words == Words::Match
                            && held.digest == digest)
                }
            };
            self.with_index(|index| {
                if !describes && !look.wiped {
                    index.wipe()?;
                    *self.registry.lock().unwrap() = None;
                    self.scripts.lock().unwrap().clear();
                    look.wiped = true;
                }
                let count = chunk.words;
                let stamp = Some(stamp);
                chunk_check::remember(
                    index,
                    chunk.number,
                    &Known {
                        words,
                        stamp,
                        digest,
                        count,
                    },
                )
            })?;
        }
        if self.replaced.load(Ordering::Acquire) != replaced {
            // The index became another one meanwhile, which may lack digests
            // that were stored in the one before: the next look takes them.
            look.wiped = true;
        } else if look.left == 0 {
            if every {
                *self.hashed.lock().unwrap() = Some(now.0.clone());
            }
            *self.compared.lock().unwrap() = Some(now);
        }
        *self.unread.lock().unwrap() = unread;
        Ok(look)
    }

    /// Looks at the recording again before a request about steps is answered,
    /// so an answer never comes from an index of files that changed or are
    /// gone. A stream still written is looked at by its builder at every slice.
    pub fn recheck(&self, recording: &Recording) -> Result<()> {
        self.take_facts(recording);
        self.files.refresh()?;
        if self.files.growing() {
            return Ok(());
        }
        let look = self.compare_files(Some(Instant::now() + REQUEST_HASHING), false)?;
        if look.left > 0 {
            return Err(StreamError::new(
                Reason::Changed,
                format!(
                    "{} of the chunk files of stream {} changed since the index was built and are being compared with their digests; ask again",
                    look.left, self.number
                ),
            ));
        }
        Ok(())
    }

    /// Takes the digests that were never taken, for at most `budget`, and says
    /// whether some are left.
    pub fn take_digests(&self, budget: Duration) -> Result<bool> {
        if self.digests_taken() {
            return Ok(false);
        }
        Ok(self
            .compare_files(Some(Instant::now() + budget), true)?
            .left
            > 0)
    }

    fn digests_taken(&self) -> bool {
        let hashed = self.hashed.lock().unwrap().clone();
        hashed.is_some_and(|hashed| Arc::ptr_eq(&hashed, &self.files.table()))
    }

    /// Remembers which files an index was read from, up to word `indexed`.
    fn remember_read(&self, index: &Index, table: &Table, indexed: u64) -> Result<()> {
        let known = chunk_check::known(index)?;
        for chunk in &table.chunks {
            if chunk.header_words != 0
                && chunk.first < indexed
                && !known.contains_key(&chunk.number)
            {
                let read = Known {
                    words: Words::Read,
                    stamp: Some(chunk.stamp),
                    digest: String::new(),
                    count: chunk.words,
                };
                chunk_check::remember(index, chunk.number, &read)?;
            }
        }
        Ok(())
    }

    /// What is known of the digests of the chunk files.
    fn digests(&self, index: &Index) -> Result<Digests> {
        Ok(Digests {
            known: chunk_check::known(index)?,
            unread: self.unread.lock().unwrap().clone(),
        })
    }

    /// Sets the words between checkpoints for later builds.
    pub fn set_checkpoint_interval(&self, words: u64) {
        self.interval.store(words.max(1), Ordering::Relaxed);
    }

    /// Reads the manifest and the folder again, as the recorder may have
    /// replaced the manifest.
    pub fn refresh_manifest(&self) -> Result<()> {
        let recording = Recording::open(&self.session)?.ok_or_else(|| {
            StreamError::new(Reason::Container, "the session has no recording folder now")
        })?;
        self.take_facts(&recording);
        Ok(())
    }

    fn take_facts(&self, recording: &Recording) {
        self.files
            .set_state(recording.manifest.as_ref(), self.number);
        *self.facts.lock().unwrap() = Facts::of(recording);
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
        self.held()?.writing(f)
    }

    /// Walks the stream and indexes it, for at most `budget`. Safe to call
    /// again and again: it goes on from the last checkpoint.
    pub fn build(&self, budget: Option<Duration>) -> Result<BuildReport> {
        Ok(self.build_on(budget)?.0)
    }

    /// The same, with how many changed chunk files are still to be compared with
    /// their digests before the index can be built on.
    fn build_on(&self, budget: Option<Duration>) -> Result<(BuildReport, u64)> {
        self.refresh_manifest()?;
        self.files.refresh()?;
        let look = self.compare_files(budget.map(|budget| Instant::now() + budget), false)?;
        let table = self.files.table();
        let mut index = self.held()?;
        if look.left > 0 {
            // Whether the index can be built on is not known yet.
            return Ok((build::report(&index)?, look.left));
        }
        let interval = self.interval.load(Ordering::Relaxed);
        let report = index.writing(|index| {
            let report = build::build_every(&self.files, &self.codes, index, budget, interval)?;
            self.store_identity(index, report.indexed.word)?;
            self.remember_read(index, &table, report.indexed.word)?;
            Ok(report)
        })?;
        *self.registry.lock().unwrap() = None;
        Ok((report, 0))
    }

    /// One slice of what is to be done for the stream as its files are now: its
    /// index first, then the digests nobody took. Returns whether more is left.
    pub fn index_more(&self, slice: Duration) -> Result<bool> {
        if !(self.progress()?.complete && self.is_final()) {
            let (report, left) = self.build_on(Some(slice))?;
            if left > 0 || (!report.reached_end && report.error.is_none()) {
                return Ok(true);
            }
        }
        // A stream still written has no digest for its last chunk.
        Ok(self.is_final() && self.take_digests(slice)?)
    }

    /// Whether `index_more` has something to do, given `progress` of now.
    pub fn is_behind(&self, progress: &Progress) -> bool {
        !progress.complete || (self.is_final() && !self.digests_taken())
    }

    /// The registry as the index holds it, loaded again when the index grew.
    pub fn registry(&self) -> Result<Arc<Registry>> {
        let index = self.held()?;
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

    /// The index for one answer.
    fn snapshot(&self) -> Result<Index> {
        let seen = self.seen.lock().unwrap().clone();
        let path = if seen.suspected == index_db::suspected() {
            seen.home.path
        } else {
            self.held()?.home().path
        };
        match path {
            Some(path) => Index::snapshot(&path),
            None => self.held()?.copy(),
        }
    }

    /// The index as it is now, without waiting for the builder.
    pub fn indexed(&self) -> Result<Indexed> {
        let growing = self.files.growing();
        let index = self.snapshot()?;
        Ok(Indexed {
            growing,
            reg: self.registry_in(&index)?,
            progress: self.progress_in(&index)?,
            index,
        })
    }

    pub fn progress(&self) -> Result<Progress> {
        let index = self.held()?;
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
            error: self.first_damage(index, report.error)?,
            persist_error: self.seen.lock().unwrap().home.reason.clone(),
        })
    }

    /// The first place the stream cannot be read or is not what was recorded:
    /// where the decoder stopped, or the first file that is missing, cut or
    /// known to hold other words, whichever comes first. A stream still
    /// written has no files to judge yet.
    fn first_damage(&self, index: &Index, decoder: Option<StreamError>) -> Result<Option<Damage>> {
        let decoder = decoder.map(|e| Damage {
            reason: e.reason.name(),
            word: e.pos.map(|p| p.word),
            bits: e.pos.map(|p| p.bits),
            message: e.message,
        });
        let facts = self.facts.lock().unwrap().clone();
        let stored = |word, message| Damage {
            reason: Reason::Container.name(),
            word: Some(word),
            bits: Some(0),
            message,
        };
        let files = if let Some(error) = facts.manifest_error {
            Some(stored(0, format!("the manifest cannot be read: {error}")))
        } else if let Some(manifest) = facts.manifest.filter(|_| !self.files.growing())
            && let Some(entry) = manifest.stream(self.number)
        {
            let chunks = &self.files.table().chunks;
            let two = verify::check_files(entry, chunks, &self.digests(index)?, manifest.closed);
            (two.state == "fail")
                .then(|| stored(two.word.unwrap_or(0), two.message.unwrap_or_default()))
        } else {
            None
        };
        Ok(match (files, decoder) {
            (Some(files), Some(decoder)) if decoder.word < files.word => Some(decoder),
            (files, decoder) => files.or(decoder),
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
        start_in(&*self.held()?, place)
    }

    /// The verdict, built after indexing for up to `budget`.
    pub fn verdict(&self, budget: Option<Duration>) -> Result<Verdict> {
        self.verdict_by(budget, None)
    }

    /// The same, with the digests of the chunk files taken until `hashing`: a
    /// chunk that was not reached by then leaves condition 2 pending.
    pub fn verdict_by(
        &self,
        budget: Option<Duration>,
        hashing: Option<Instant>,
    ) -> Result<Verdict> {
        let building = budget != Some(Duration::ZERO);
        let mut report = None;
        if building {
            report = Some(self.build(budget)?);
        } else {
            self.refresh_manifest()?;
            self.files.refresh()?;
        }
        // A digest that fails can take the index with it, and what was read
        // from it.
        if self.compare_files(hashing, true)?.wiped && building {
            report = Some(self.build(budget)?);
        }
        let report = match report {
            Some(report) => report,
            None => build::report(&*self.held()?)?,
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
        let index = self.held()?;
        let recording = RecordingFacts {
            manifest: facts.manifest.as_ref(),
            manifest_error: facts.manifest_error.as_deref(),
            unlisted: &facts.unlisted,
        };
        let digests = self.digests(&index)?;
        let (one, two) = verify::check_container(&recording, entry.as_ref(), &chunks, &digests);
        let begin = index.begin()?;
        let light = begin.is_some_and(|b| b.light());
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
        let listed = entry
            .iter()
            .flat_map(|entry| &entry.chunks)
            .fold(0, |sum: u64, chunk| sum.saturating_add(chunk.words));
        let short = listed > words;
        let fresh = report.len_at_end >= words && !short;
        let mut walk = verify::check_walk(&report, coverage, light, &state, words, fresh);
        if short {
            walk = verify::stopped_short(walk, report.cut, words, listed);
        }
        let [three, four, five] = walk;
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
            && is_light(h.payload)
        {
            return Err(StreamError::new(
                Reason::StepsNotRecorded,
                format!(
                    "stream {} is a light recording: it holds what came in from outside the page's code and none of the steps. To get the steps, replay it with tools/replay-recording.py and ask again with replay and the number of that replay",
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

/// Whether a chunk's digest is to be taken now. One that the index was read
/// from and whose file has another stamp is, whatever else: what is held of it
/// is about other bytes. A copy of a session has new inodes and nothing else,
/// so its requests do not wait for every file to be hashed again; its verdict
/// does.
fn digest_is_open(
    held: Option<&Known>,
    chunk: &ChunkMeta,
    expected: Option<&str>,
    every: bool,
) -> bool {
    let untaken = every
        && expected.is_some_and(|expected| {
            held.is_none_or(|held| held.matches(chunk, expected).is_none())
        });
    let changed = held.is_some_and(|held| !held.is_of(chunk) && !held.is_copied_to(chunk));
    untaken || changed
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
