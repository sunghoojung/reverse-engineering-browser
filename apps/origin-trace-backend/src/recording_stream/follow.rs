//! The worker that keeps the indexes of the open streams up with their files.
//!
//! It works on the streams that are due and looks at no other, so a session at
//! rest costs one look at its manifest, however many streams and stream
//! folders it has. A stream is due when its reader is opened, when a request
//! asks for it (`ask`), and when the recorder's manifest, which is replaced
//! every two seconds while something is recorded, says something new of it.
use super::{
    reader::StreamReader,
    source::{Manifest, ManifestStream},
};
use crate::file_stamp::Stamp;
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

/// How long the worker spends on one stream before it turns to the next.
const SLICE: Duration = Duration::from_millis(200);
/// How long it waits, when no stream is due, before it looks at the manifests.
const LOOK_AGAIN: Duration = Duration::from_millis(400);
/// How often a stream that cannot be indexed is tried before it waits for a
/// request or for the manifest.
const TRIES: u32 = 3;

/// A stream of a session folder.
type Key = (PathBuf, u64);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Shared {
    readers: Mutex<HashMap<Key, Arc<StreamReader>>>,
    /// The folders those readers are of: a session, and each replay of it.
    sessions: Mutex<BTreeSet<PathBuf>>,
    due: Mutex<BTreeSet<Key>>,
    /// Told of every new entry in `due`, and of the end.
    asked: Condvar,
    stop: AtomicBool,
    /// Slices worked, for the tests.
    slices: AtomicU64,
}

/// The open readers and their worker, which ends with this.
#[derive(Default)]
pub struct Follower {
    shared: Arc<Shared>,
    started: Mutex<bool>,
}

impl Follower {
    pub fn reader(&self, session: &Path, stream: u64) -> Option<Arc<StreamReader>> {
        lock(&self.shared.readers)
            .get(&(session.to_path_buf(), stream))
            .cloned()
    }

    /// Keeps a reader that was just opened, and has its index built.
    pub fn insert(&self, reader: &Arc<StreamReader>) {
        lock(&self.shared.sessions).insert(reader.session().to_path_buf());
        lock(&self.shared.readers).insert(key(reader), reader.clone());
        self.ask(reader);
        let mut started = lock(&self.started);
        if !*started {
            let shared = self.shared.clone();
            *started = std::thread::Builder::new()
                .name("recording-index".into())
                .spawn(move || run(&shared))
                .is_ok();
        }
    }

    /// Has the worker look at a stream now.
    pub fn ask(&self, reader: &StreamReader) {
        lock(&self.shared.due).insert(key(reader));
        self.shared.asked.notify_one();
    }

    /// Drops every reader of `session` and of the folders in it.
    pub fn forget(&self, session: &Path) {
        lock(&self.shared.readers).retain(|(path, _), _| !path.starts_with(session));
        lock(&self.shared.sessions).retain(|path| !path.starts_with(session));
    }

    #[cfg(test)]
    pub fn slices(&self) -> u64 {
        self.shared.slices.load(Ordering::Relaxed)
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _due = lock(&self.shared.due);
        self.shared.asked.notify_one();
    }
}

fn key(reader: &StreamReader) -> Key {
    (reader.session().to_path_buf(), reader.number)
}

/// The manifest of a session as the worker last read it.
#[derive(Default)]
struct Seen {
    stamp: Option<Stamp>,
    closed: bool,
    streams: HashMap<u64, ManifestStream>,
}

impl Seen {
    /// Reads the manifest when it is not the file it was, and returns the
    /// streams it says something new of.
    fn look(&mut self, session: &Path) -> Vec<u64> {
        let recording = session.join("recording");
        // Taken before the file is read: one replaced in between is read again.
        let stamp = std::fs::metadata(recording.join("manifest.json"))
            .ok()
            .map(|metadata| Stamp::of(&metadata));
        if stamp == self.stamp {
            return Vec::new();
        }
        self.stamp = stamp;
        // One that cannot be read says nothing of any stream. A request reads
        // it itself and names what is wrong with it.
        let Ok(Some(manifest)) = Manifest::read(&recording) else {
            *self = Self {
                stamp,
                ..Self::default()
            };
            return Vec::new();
        };
        let ended = manifest.closed != self.closed;
        let before = std::mem::take(&mut self.streams);
        self.closed = manifest.closed;
        self.streams = manifest
            .streams
            .into_iter()
            .map(|entry| (entry.stream, entry))
            .collect();
        self.streams
            .iter()
            .filter(|(stream, entry)| ended || before.get(stream) != Some(entry))
            .map(|(stream, _)| *stream)
            .collect()
    }
}

fn run(shared: &Shared) {
    let mut seen: HashMap<PathBuf, Seen> = HashMap::new();
    let mut failures: HashMap<Key, u32> = HashMap::new();
    let ended = || shared.stop.load(Ordering::Relaxed);
    while !ended() {
        let sessions = lock(&shared.sessions).clone();
        seen.retain(|session, _| sessions.contains(session));
        for session in sessions {
            let news = seen.entry(session.clone()).or_default().look(&session);
            lock(&shared.due).extend(news.into_iter().map(|stream| (session.clone(), stream)));
        }
        let due = std::mem::take(&mut *lock(&shared.due));
        let (mut unfinished, mut failed) = (Vec::new(), Vec::new());
        for key in due {
            if ended() {
                return;
            }
            let Some(reader) = lock(&shared.readers).get(&key).cloned() else {
                continue;
            };
            shared.slices.fetch_add(1, Ordering::Relaxed);
            match reader.index_more(SLICE) {
                Ok(more) => {
                    failures.remove(&key);
                    if more {
                        unfinished.push(key);
                    }
                }
                Err(_) => {
                    let tries = failures.entry(key.clone()).or_default();
                    *tries += 1;
                    if *tries < TRIES {
                        failed.push(key);
                    } else {
                        failures.remove(&key);
                    }
                }
            }
        }
        let mut due = lock(&shared.due);
        due.extend(unfinished);
        if due.is_empty() && !ended() {
            due = shared
                .asked
                .wait_timeout(due, LOOK_AGAIN)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        due.extend(failed);
    }
}
