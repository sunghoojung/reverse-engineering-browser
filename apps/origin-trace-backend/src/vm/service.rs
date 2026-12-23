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
use super::{Kept, Progress, analyze_again, capture_mode, document::Analysis};
use crate::{
    error::{Code, Error, Result},
    evidence,
    file_stamp::Stamp,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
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
}

pub(crate) enum Answer {
    Ready(Arc<Published>),
    /// The wait ran out first.
    Running(Waiting),
}

/// How far the analysis was when a wait for it ran out.
pub(crate) struct Waiting {
    progress: Arc<Progress>,
    /// The running analysis is of an earlier state; the caller's is next.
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
    /// None until the run has looked at the stores.
    inputs: Option<Inputs>,
    progress: Arc<Progress>,
}

struct Latest {
    run: u64,
    inputs: Inputs,
    documents: Arc<Published>,
}

#[derive(Default)]
struct State {
    /// Runs begun so far, which numbers them.
    begun: u64,
    running: Option<Run>,
    /// A caller waits for a run that has not begun.
    wanted: bool,
    latest: Option<Latest>,
    /// The last run that failed. Only the callers of that run hear of it.
    failed: Option<(u64, Error)>,
    /// The evidence was cleared: what the worker keeps of it goes too.
    forget: bool,
    closed: bool,
    worker: bool,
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
        let inputs = tokio::task::spawn_blocking(move || Inputs::of(&shared.root, &shared.store))
            .await
            .map_err(|error| Error::new(500, error.to_string()))?;
        let (run, mut finished) = {
            let mut state = self.0.lock();
            if state.closed {
                return Err(closed());
            }
            if let Some(latest) = &state.latest
                && latest.inputs.same(&inputs)
            {
                return Ok(Answer::Ready(latest.documents.clone()));
            }
            let joins = state
                .running
                .as_ref()
                .and_then(|run| run.inputs.as_ref())
                .is_some_and(|running| running.same(&inputs));
            let run = state.begun + u64::from(!joins);
            if !joins {
                self.0.start(&mut state)?;
            }
            (run, self.0.finished.subscribe())
        };
        let ended = tokio::time::timeout(wait, finished.wait_for(|ended| *ended >= run)).await;
        let state = self.0.lock();
        if ended.is_err() && *self.0.finished.borrow() < run {
            return Ok(Answer::Running(Waiting {
                next: state.begun < run,
                progress: state
                    .running
                    .as_ref()
                    .map(|run| run.progress.clone())
                    .unwrap_or_default(),
            }));
        }
        match (&state.latest, &state.failed) {
            _ if state.closed => Err(closed()),
            (Some(latest), _) if latest.run >= run => Ok(Answer::Ready(latest.documents.clone())),
            (_, Some((_, error))) => Err(error.clone()),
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
                    self.end(state);
                    continue;
                }
                if let Some(running) = &mut state.running {
                    running.inputs = Some(inputs.clone());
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
                Ok(documents) => state.latest.replace(Latest {
                    run,
                    inputs,
                    documents: Arc::new(Published {
                        analysis: Arc::new(documents.analysis),
                        opcode_workspace: documents.opcode_workspace,
                        host_links: documents.host_links,
                    }),
                }),
                Err(error) => {
                    state.failed = Some((run, error));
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
    /// far it is, and how to wait for it.
    pub(crate) fn document(&self) -> Value {
        json!({
            "contract_version": 1,
            "document_kind": "vm-analysis-progress",
            "incomplete": format!("{} Ask again with wait_ms.", self.sentence()),
            "progress": {
                "state": if self.next { "next" } else { "running" },
                "event_store_bytes_read": self.progress.bytes(),
                "event_store_bytes": self.progress.of_bytes(),
                "artifacts_analyzed": self.progress.artifacts(),
                "artifacts": self.progress.of_artifacts(),
            },
        })
    }

    pub(crate) fn sentence(&self) -> String {
        let (artifacts, of_artifacts) = (self.progress.artifacts(), self.progress.of_artifacts());
        let far = if of_artifacts > 0 {
            format!("{artifacts} of {of_artifacts} artifacts analyzed")
        } else {
            let percent = match (self.progress.bytes(), self.progress.of_bytes()) {
                (_, 0) => 0,
                (bytes, of_bytes) => u128::from(bytes) * 100 / u128::from(of_bytes),
            };
            format!("{percent}% of the event store read")
        };
        if self.next {
            format!(
                "An earlier VM analysis is running ({far}); the one of the session as it is now is next."
            )
        } else {
            format!("The VM analysis is still running: {far}.")
        }
    }
}

#[cfg(all(test, unix))]
#[path = "service_tests.rs"]
mod tests;
