//! The one VM analysis of a backend. A worker thread of its own runs it, one
//! run for one state of the stores, so an analysis never holds a reader a
//! cheap read needs. A caller whose state is published gets it at once, one
//! whose state is being analyzed joins that run, and any other waits for the
//! next run, which every caller of a later state shares.
//!
//! A run goes on when its callers left, and what it found is published for
//! the next call: a client that gave up asks again, and stopping would make
//! each of its calls start from nothing. The next run goes on from where this
//! one stopped, so finishing costs a later caller nothing.
//!
//! A session can grow between the calls of one that waits less long than a
//! run takes, so that no run it waits for would ever be done in time. When a
//! wait runs out, the last analysis published answers, named as one of an
//! earlier state, and only without one the caller is told how far the run is.
use super::{Kept, Progress, analyze_again, capture_mode, document::Analysis};
use crate::{
    error::{Code, Error, Result},
    evidence,
    file_stamp::Stamp,
    validation::now_ms,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// How long a caller waits when it does not say, below the 30 seconds after
/// which `reb-api` and most clients give up on a request.
pub(crate) const DEFAULT_WAIT_MS: u64 = 20_000;

/// The documents of one run, shared by every reader and never copied for one:
/// a long session's workspace has thousands of handlers.
pub(crate) struct Published {
    pub analysis: Arc<Analysis>,
    pub opcode_workspace: Result<Value>,
    pub host_links: Result<Value>,
    /// They are here only, since the store is read-only.
    pub unwritten: bool,
}

pub(crate) enum Answer {
    Ready(Arc<Published>),
    /// The wait ran out first. These are of an earlier state of the stores, and
    /// hold every record stored before this time in Unix milliseconds.
    Earlier(Arc<Published>, u64),
    /// The wait ran out first, and nothing has been published yet.
    Running(Waiting),
}

/// How far the analysis was when a wait for it ran out.
pub(crate) struct Waiting {
    progress: Arc<Progress>,
    /// How long that analysis has been running.
    elapsed: Duration,
    /// It is of an earlier state; the caller's is next.
    next: bool,
}

/// The state of the files an analysis reads.
#[derive(Clone, PartialEq)]
struct Inputs {
    /// By content while they may still change within one tick of the file
    /// clock: each run reads them whole in any case.
    manifest: String,
    provenance: String,
    /// The event store only grows, so its stamp and its last bytes tell its
    /// states apart without reading it.
    store: (Stamp, Vec<u8>),
}

struct Run {
    /// None until the run has looked at the stores. With them, when the stores
    /// were last seen in this state, in Unix milliseconds.
    inputs: Option<(Inputs, u64)>,
    started: Instant,
    progress: Arc<Progress>,
}

struct Latest {
    run: u64,
    inputs: Inputs,
    /// As of its [`Run`].
    seen_ms: u64,
    documents: Arc<Published>,
}

struct Failed {
    error: Error,
    /// A caller has heard of it.
    told: bool,
}

#[derive(Default)]
struct State {
    /// Runs begun so far, which numbers them.
    begun: u64,
    running: Option<Run>,
    /// A caller waits for a run that has not begun.
    wanted: bool,
    latest: Option<Latest>,
    /// The last run that failed, until one is published.
    failed: Option<Failed>,
    /// The evidence was cleared: what the worker keeps of it goes too.
    forget: bool,
    closed: bool,
    worker: bool,
    /// The log says that the documents of a read-only store are not written.
    told_unwritten: bool,
}

struct Shared {
    root: PathBuf,
    store: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    /// The number of the last run that ended, with or without documents.
    finished: watch::Sender<u64>,
    /// Holds a run that has looked at the stores until a test lets it go on.
    #[cfg(test)]
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

pub(crate) struct Service(Arc<Shared>);

impl Inputs {
    fn of(root: &Path, store: &Path) -> Self {
        Self {
            manifest: evidence::observed_identity(&root.join("manifest.jsonl"), false),
            provenance: evidence::observed_identity(&root.join(capture_mode::FILE_NAME), false),
            store: (
                store
                    .symlink_metadata()
                    .map(|metadata| Stamp::of(&metadata))
                    .unwrap_or_default(),
                tail(store).unwrap_or_default(),
            ),
        }
    }

    /// Whether both are one state. Without a change time and an inode (any
    /// system but Unix) a rewritten store can look the same, so there every
    /// call is analyzed.
    fn same(&self, other: &Self) -> bool {
        cfg!(unix) && self == other
    }
}

fn tail(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = evidence::regular_file(path)?;
    let end = file.metadata()?.len();
    file.seek(SeekFrom::Start(end.saturating_sub(64)))?;
    let mut bytes = Vec::new();
    file.take(64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Service {
    pub(crate) fn new(root: PathBuf, store: PathBuf) -> Self {
        Self(Arc::new(Shared {
            root,
            store,
            state: Mutex::default(),
            wake: Condvar::new(),
            finished: watch::Sender::new(0),
            #[cfg(test)]
            gate: Mutex::default(),
        }))
    }

    /// Holds every run from here on until the sender is dropped.
    #[cfg(test)]
    pub(crate) fn hold(&self) -> std::sync::mpsc::Sender<()> {
        let (held, gate) = std::sync::mpsc::channel();
        *self.0.gate.lock().unwrap() = Some(gate);
        held
    }

    /// The documents of the stores as they are at the time of the call, or
    /// how far their analysis is after `wait`.
    pub(crate) async fn documents(&self, wait: Duration) -> Result<Answer> {
        let shared = self.0.clone();
        let seen_ms = now_ms();
        let inputs = tokio::task::spawn_blocking(move || Inputs::of(&shared.root, &shared.store))
            .await
            .map_err(|error| Error::new(500, error.to_string()))?;
        let (run, mut finished) = {
            let mut state = self.0.lock();
            if state.closed {
                return Err(closed());
            }
            if let Some(latest) = &mut state.latest
                && latest.inputs.same(&inputs)
            {
                latest.seen_ms = latest.seen_ms.max(seen_ms);
                return Ok(Answer::Ready(latest.documents.clone()));
            }
            let mut joins = false;
            if let Some((running, seen)) =
                state.running.as_mut().and_then(|run| run.inputs.as_mut())
                && running.same(&inputs)
            {
                *seen = seen_ms.max(*seen);
                joins = true;
            }
            let run = state.begun + u64::from(!joins);
            if !joins {
                self.0.start(&mut state)?;
            }
            (run, self.0.finished.subscribe())
        };
        let ended = tokio::time::timeout(wait, finished.wait_for(|ended| *ended >= run)).await;
        let mut state = self.0.lock();
        let state = &mut *state;
        if ended.is_err() && *self.0.finished.borrow() < run {
            // The callers of a run that failed may all have left before it did.
            if let Some(failed) = &mut state.failed
                && !std::mem::replace(&mut failed.told, true)
            {
                return Err(failed.error.clone());
            }
            if let Some(latest) = &state.latest {
                return Ok(Answer::Earlier(latest.documents.clone(), latest.seen_ms));
            }
            let running = state.running.as_ref();
            return Ok(Answer::Running(Waiting {
                next: state.begun < run,
                elapsed: running.map_or(Duration::ZERO, |run| run.started.elapsed()),
                progress: running.map(|run| run.progress.clone()).unwrap_or_default(),
            }));
        }
        match (&state.latest, &mut state.failed) {
            _ if state.closed => Err(closed()),
            (Some(latest), _) if latest.run >= run => Ok(Answer::Ready(latest.documents.clone())),
            (_, Some(failed)) => {
                failed.told = true;
                Err(failed.error.clone())
            }
            _ => Err(closed()),
        }
    }

    /// The last documents published, of whatever state. It starts nothing.
    pub(crate) fn latest(&self) -> Option<Arc<Published>> {
        let state = self.0.lock();
        state.latest.as_ref().map(|latest| latest.documents.clone())
    }

    /// Forgets everything read from the evidence, which was cleared. A run
    /// over it stops, and its callers get the run after it.
    pub(crate) fn reset(&self) {
        let mut state = self.0.lock();
        state.latest = None;
        if let Some(failed) = &mut state.failed {
            failed.told = true;
        }
        state.forget = true;
        if let Some(run) = &state.running {
            run.progress.stop();
        }
        self.0.wake.notify_one();
    }

    /// Ends the worker and answers everyone who waits for it.
    pub(crate) fn close(&self) {
        let mut state = self.0.lock();
        state.closed = true;
        if let Some(run) = &state.running {
            run.progress.stop();
        }
        self.0.wake.notify_one();
        drop(state);
        self.0.finished.send_replace(u64::MAX);
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.close();
    }
}

fn closed() -> Error {
    Error::new(503, "The backend is stopping").with_code(Code::DependencyUnavailable)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks the worker for a run, and starts the worker with the first one.
    fn start(self: &Arc<Self>, state: &mut State) -> Result<()> {
        if !state.worker {
            let shared = self.clone();
            std::thread::Builder::new()
                .name("vm-analysis".into())
                .spawn(move || shared.work())?;
            state.worker = true;
        }
        state.wanted = true;
        self.wake.notify_one();
        Ok(())
    }

    fn work(&self) {
        let mut kept = Kept::default();
        while let Some(progress) = self.begin(&mut kept) {
            let seen_ms = now_ms();
            let inputs = Inputs::of(&self.root, &self.store);
            {
                let mut state = self.lock();
                let run = state.begun;
                if let Some(latest) = &mut state.latest
                    && latest.inputs.same(&inputs)
                {
                    // Two callers of one state came before its run looked at
                    // the stores; the second one's run is the first one's.
                    latest.run = run;
                    latest.seen_ms = latest.seen_ms.max(seen_ms);
                    self.end(state);
                    continue;
                }
                if let Some(running) = &mut state.running {
                    running.inputs = Some((inputs.clone(), seen_ms));
                }
            }
            #[cfg(test)]
            if let Some(held) = &*self.gate.lock().unwrap() {
                held.recv().unwrap_err();
            }
            let analyzed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                analyze_again(&mut kept, &self.root, &self.store, &progress)
            }))
            .unwrap_or_else(|_| {
                // What a run that broke left behind is not gone on from.
                kept = Kept::default();
                Err(Error::new(500, "The VM analysis failed"))
            });
            let mut state = self.lock();
            if progress.stopped() {
                // No answer: the callers of this run take the next one.
                state.running = None;
                state.wanted |= self.finished.receiver_count() > 0;
                continue;
            }
            let run = state.begun;
            let replaced = match analyzed {
                Ok(documents) => {
                    if let Some(error) = &documents.unwritten
                        && !std::mem::replace(&mut state.told_unwritten, true)
                    {
                        eprintln!(
                            "The VM analysis is kept in memory until the backend stops: {}",
                            error.message
                        );
                    }
                    // A caller that joined has seen the same state later.
                    let running = state.running.as_ref().and_then(|run| run.inputs.as_ref());
                    let seen_ms = running.map_or(seen_ms, |(_, seen_ms)| *seen_ms);
                    state.failed = None;
                    state.latest.replace(Latest {
                        run,
                        inputs,
                        seen_ms,
                        documents: Arc::new(Published {
                            analysis: Arc::new(documents.analysis),
                            opcode_workspace: documents.opcode_workspace,
                            host_links: documents.host_links,
                            unwritten: documents.unwritten.is_some(),
                        }),
                    })
                }
                Err(error) => {
                    state.failed = Some(Failed { error, told: false });
                    None
                }
            };
            self.end(state);
            drop(replaced);
        }
    }

    /// Waits until a run is wanted and begins it; none when the service
    /// closed.
    fn begin(&self, kept: &mut Kept) -> Option<Arc<Progress>> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if std::mem::take(&mut state.forget) {
                *kept = Kept::default();
            }
            if std::mem::take(&mut state.wanted) {
                break;
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let progress = Arc::new(Progress::default());
        state.begun += 1;
        state.running = Some(Run {
            inputs: None,
            started: Instant::now(),
            progress: progress.clone(),
        });
        Some(progress)
    }

    fn end(&self, mut state: MutexGuard<'_, State>) {
        state.running = None;
        let run = state.begun;
        drop(state);
        self.finished
            .send_if_modified(|ended| std::mem::replace(ended, run.max(*ended)) < run);
    }
}

impl Waiting {
    /// What a caller whose wait ran out is told: that the analysis runs, how
    /// far it is, and to ask again.
    pub(crate) fn document(&self) -> Value {
        let mut progress = self.progress.value();
        progress["elapsed_ms"] = json!(self.elapsed.as_millis() as u64);
        json!({
            "status": "running",
            "progress": progress,
            "next_step": if self.next {
                "An analysis of an earlier state of the session is running, and one of its state now runs next. Both go on without this request: send it again to wait for the answer."
            } else {
                "The session is being analyzed. The analysis goes on without this request and its answer is kept: send the same request again to wait for it."
            },
        })
    }
}

#[cfg(all(test, unix))]
#[path = "service_tests.rs"]
mod tests;
