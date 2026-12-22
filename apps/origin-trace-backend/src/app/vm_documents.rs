//! The VM documents of the stores as they are: computed once, kept for later
//! reads, and still computed when the request that asked first has gone. A
//! long session takes minutes to analyze, longer than a caller may wait, so an
//! analysis belongs to the backend and not to one request.

use super::App;
use crate::{
    error::{Error, Result},
    evidence, vm,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::watch;

pub(super) struct VmDocumentsCache {
    signature: String,
    /// Shared, never copied per read: a long session's analysis lists every
    /// artifact, so its results stay on disk and a full read streams them.
    pub(super) analysis: Arc<vm::Analysis>,
    pub(super) opcode_workspace: Result<Value>,
    pub(super) host_links: Result<Value>,
}

type Outcome = Result<Arc<VmDocumentsCache>>;

struct Running {
    started: Instant,
    progress: Arc<vm::Progress>,
    done: watch::Receiver<Option<Outcome>>,
}

#[derive(Default)]
struct State {
    cached: Option<Arc<VmDocumentsCache>>,
    /// The outcome of an analysis that ended after every caller had stopped
    /// waiting. The next caller that bounds its wait takes it, whatever the
    /// session has recorded since, and is told when it has: of a session that
    /// grows faster than it is analyzed, no answer would ever be current.
    unread: Option<Outcome>,
    running: Option<Running>,
}

#[derive(Default, Clone)]
pub(super) struct VmDocuments(Arc<Mutex<State>>);

/// What a read of the VM documents found.
pub(super) enum VmRead {
    Ready {
        documents: Arc<VmDocumentsCache>,
        /// The stores have changed since this analysis read them.
        store_changed: bool,
    },
    /// The analysis outlasted the caller's wait and goes on: how far it is.
    Running(Value),
}

impl VmDocuments {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last analysis, current or not, without computing one.
    pub(super) fn last(&self) -> Option<Arc<VmDocumentsCache>> {
        self.state().cached.clone()
    }
}

impl App {
    /// The documents of the stores as they are now. With `wait` the caller
    /// takes at most that long and otherwise learns how far the analysis is.
    pub(super) async fn vm_documents(&self, wait: Option<Duration>) -> Result<VmRead> {
        let deadline = wait.map(|wait| tokio::time::Instant::now() + wait);
        loop {
            let signature = self.vm_signature();
            let ready = |documents: Arc<VmDocumentsCache>| VmRead::Ready {
                store_changed: documents.signature != signature,
                documents,
            };
            let (joined, started, progress, mut done) = {
                let mut state = self.vm_documents.state();
                if let Some(cached) = &state.cached
                    && cfg!(unix)
                    && cached.signature == signature
                {
                    let cached = cached.clone();
                    state.unread = None;
                    return Ok(ready(cached));
                }
                if wait.is_some()
                    && let Some(outcome) = state.unread.take()
                {
                    return outcome.map(ready);
                }
                let joined = state.running.is_some();
                let running = state
                    .running
                    .get_or_insert_with(|| self.analyze(signature.clone()));
                (
                    joined,
                    running.started,
                    running.progress.clone(),
                    running.done.clone(),
                )
            };
            let ended = done.wait_for(Option::is_some);
            let outcome = match deadline {
                None => ended.await,
                Some(deadline) => match tokio::time::timeout_at(deadline, ended).await {
                    Ok(ended) => ended,
                    Err(_) => {
                        let mut progress = progress.value();
                        progress["elapsed_ms"] = json!(started.elapsed().as_millis() as u64);
                        return Ok(VmRead::Running(progress));
                    }
                },
            }
            .map_err(|_| Error::new(500, "The VM analysis stopped before it ended"))?
            .clone()
            .expect("an ended analysis");
            self.vm_documents.state().unread = None;
            let documents = outcome?;
            // An analysis another request started can have read the stores
            // before this one was sent, so one that is not current is made anew.
            if !joined || wait.is_some() || (cfg!(unix) && documents.signature == signature) {
                return Ok(ready(documents));
            }
        }
    }

    /// The documents, however long they take.
    pub(super) async fn whole_vm_documents(&self) -> Result<Arc<VmDocumentsCache>> {
        match self.vm_documents(None).await? {
            VmRead::Ready { documents, .. } => Ok(documents),
            VmRead::Running(_) => unreachable!("only a bounded wait ends early"),
        }
    }

    /// Starts an analysis no request can end.
    fn analyze(&self, signature: String) -> Running {
        let progress = Arc::new(vm::Progress::default());
        let (sender, done) = watch::channel(None);
        let running = Running {
            started: Instant::now(),
            progress: progress.clone(),
            done,
        };
        let (io, state) = (self.io.clone(), self.vm_documents.clone());
        let (root, store) = (self.options.artifacts.clone(), self.options.store.clone());
        tokio::spawn(async move {
            let analysis = async {
                let permit = io
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::new(503, "Evidence reader is unavailable"))?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    vm::store_documents_reporting(&root, &store, &progress)
                })
                .await
                .map_err(|error| Error::new(500, error.to_string()))?
            };
            let outcome = analysis.await.map(|documents| {
                Arc::new(VmDocumentsCache {
                    signature,
                    analysis: Arc::new(documents.analysis),
                    opcode_workspace: documents.opcode_workspace,
                    host_links: documents.host_links,
                })
            });
            let mut state = state.state();
            if let Ok(documents) = &outcome {
                state.cached = Some(documents.clone());
            }
            state.unread = Some(outcome.clone());
            state.running = None;
            drop(state);
            sender.send_replace(Some(outcome));
        });
        running
    }

    fn vm_signature(&self) -> String {
        format!(
            "{}:{}:{}",
            analysis_input_signature(&self.options.artifacts.join("manifest.jsonl")),
            analysis_input_signature(&self.options.store),
            analysis_input_signature(&self.options.artifacts.join(vm::capture_mode::FILE_NAME)),
        )
    }
}

fn analysis_input_signature(path: &Path) -> String {
    // Evidence can be restored or atomically replaced with the same length and
    // mtime. Unix identity includes change time and a content hash so a
    // same-size rewrite still misses the cache when ctime does not advance.
    // The hash is not taken through a symlink. Other platforms recompute
    // analysis rather than relying on a weaker key.
    #[cfg(unix)]
    let identity = evidence::observed_identity(path, false);
    #[cfg(not(unix))]
    let identity = String::new();
    evidence::resource_etag(path, &identity)
}
