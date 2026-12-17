//! The recordings of the sessions this backend serves: one reader per stream,
//! kept open, and one worker that indexes the streams a little at a time.
//!
//! A query never waits for an index to finish. It answers from what is
//! indexed and says how much that is, and the worker goes on in the
//! background, following a stream that is still written.
use super::{
    code_cache::CodeCache,
    error::Result,
    reader::{Progress, StreamReader},
    source::Recording,
    verify::Verdict,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// How long the worker spends on one stream before it turns to the next.
const SLICE: Duration = Duration::from_millis(200);
/// How long it waits when every stream is as indexed as it can be.
const IDLE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, Serialize)]
pub struct StreamSummary {
    pub stream: u64,
    pub process_id: Option<u64>,
    pub thread_id: Option<u64>,
    pub thread_kind: Option<u32>,
    /// The manifest's state: `writing`, `ended`, `producer_gone`, `gave_up`,
    /// `disk_full`, or `unlisted`.
    pub state: String,
    pub manifest_words: Option<u64>,
    pub verdict: Option<Verdict>,
    pub progress: Option<Progress>,
    /// Why the stream could not be opened, when it could not.
    pub error: Option<String>,
}

struct Inner {
    readers: Mutex<HashMap<(PathBuf, u64), Arc<StreamReader>>>,
    codes: Arc<CodeCache>,
    stop: AtomicBool,
    worker: Mutex<bool>,
}

pub struct Service {
    inner: Arc<Inner>,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

impl Service {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                readers: Mutex::new(HashMap::new()),
                codes: Arc::new(CodeCache::new()),
                stop: AtomicBool::new(false),
                worker: Mutex::new(false),
            }),
        }
    }

    /// The recording folder of a session, if it has one.
    pub fn recording(&self, session: &Path) -> Result<Option<Recording>> {
        Recording::open(session)
    }

    /// The reader of one stream, opened once and kept.
    pub fn reader(&self, session: &Path, stream: u64) -> Result<Arc<StreamReader>> {
        let key = (session.to_path_buf(), stream);
        if let Some(reader) = self.inner.readers.lock().unwrap().get(&key) {
            return Ok(reader.clone());
        }
        let recording = Recording::open(session)?.ok_or_else(|| {
            super::error::StreamError::new(
                super::error::Reason::Container,
                "the session has no recording folder",
            )
        })?;
        let reader = Arc::new(StreamReader::open(
            &recording,
            session,
            stream,
            self.inner.codes.clone(),
        )?);
        self.inner
            .readers
            .lock()
            .unwrap()
            .insert(key, reader.clone());
        self.start_worker();
        Ok(reader)
    }

    /// Every stream of a session with its verdict so far and how much of it
    /// the index covers. `None` when the session has no recording.
    pub fn list(&self, session: &Path) -> Result<Option<Vec<StreamSummary>>> {
        let Some(recording) = Recording::open(session)? else {
            return Ok(None);
        };
        let mut out = Vec::new();
        for stream in recording.stream_numbers() {
            let listed = recording.manifest.as_ref().and_then(|m| m.stream(stream));
            let mut summary = StreamSummary {
                stream,
                process_id: listed.map(|e| e.process_id),
                thread_id: listed.map(|e| e.thread_id),
                thread_kind: listed.map(|e| e.thread_kind),
                state: listed.map_or_else(|| "unlisted".into(), |e| e.state.clone()),
                manifest_words: listed.map(|e| e.words),
                verdict: None,
                progress: None,
                error: None,
            };
            match self.reader(session, stream).and_then(|reader| {
                let verdict = reader.verdict(Some(Duration::ZERO))?;
                Ok((verdict, reader.progress()?))
            }) {
                Ok((verdict, progress)) => {
                    summary.verdict = Some(verdict);
                    summary.progress = Some(progress);
                }
                Err(error) => summary.error = Some(error.to_string()),
            }
            out.push(summary);
        }
        Ok(Some(out))
    }

    fn start_worker(&self) {
        let mut started = self.inner.worker.lock().unwrap();
        if *started {
            return;
        }
        *started = true;
        let inner: Weak<Inner> = Arc::downgrade(&self.inner);
        std::thread::Builder::new()
            .name("recording-index".into())
            .spawn(move || work(inner))
            .ok();
    }

    /// Drops every reader of a session, so its files can be removed.
    pub fn forget(&self, session: &Path) {
        self.inner
            .readers
            .lock()
            .unwrap()
            .retain(|(path, _), _| path != session);
    }

    /// What `capture clear` does to recordings: the recording folder and the
    /// index folder of the session are removed, and no reader keeps them.
    pub fn clear(&self, session: &Path) -> std::io::Result<()> {
        self.forget(session);
        for name in ["recording", "recording-index"] {
            let path = session.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() || meta.is_file() => {
                    std::fs::remove_file(&path)?
                }
                Ok(_) => std::fs::remove_dir_all(&path)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
    }
}

/// The index worker: one slice per stream that is not as indexed as it can
/// be, until the service goes.
fn work(inner: Weak<Inner>) {
    loop {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if inner.stop.load(Ordering::Relaxed) {
            return;
        }
        let readers: Vec<_> = inner.readers.lock().unwrap().values().cloned().collect();
        let mut worked = false;
        for reader in readers {
            if inner.stop.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(progress) = reader.progress()
                && progress.complete
                && reader.is_final()
            {
                continue;
            }
            match reader.build(Some(SLICE)) {
                Ok(report) => {
                    worked |= !report.reached_end && report.error.is_none();
                }
                Err(_) => {}
            }
        }
        drop(inner);
        if !worked {
            std::thread::sleep(IDLE);
        }
    }
}
