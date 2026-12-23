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
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::watch;

/// A store this small is read for its digest while the caller waits, in less
/// time than an analysis takes to start. A longer one is read by the analysis:
/// the event store of a long session is gigabytes.
const PROMPT_DIGEST_BYTES: u64 = 16 * 1024 * 1024;

pub(super) struct VmDocumentsCache {
    /// The stores before the analysis read them.
    stores: Signature,
    /// Shared, never copied per read: a long session's analysis lists every
    /// artifact, so its results stay on disk and a full read streams them.
    pub(super) analysis: Arc<vm::Analysis>,
    pub(super) opcode_workspace: Result<Value>,
    pub(super) host_links: Result<Value>,
}

type Outcome = Result<Arc<VmDocumentsCache>>;

/// The files an analysis reads.
struct Stores([PathBuf; 3]);

/// What tells one state of the stores from another. The digests are the
/// answer; the metadata alone can already say that a file has changed.
struct Signature {
    metadata: String,
    digests: String,
}

impl Stores {
    fn metadata(&self) -> String {
        self.each(|path| Some(evidence::observed_metadata(path)))
            .expect("metadata takes no read")
    }

    /// The digests, or None when a long store has to be read for one.
    fn prompt_digests(&self) -> Option<String> {
        self.each(|path| {
            if cfg!(unix) {
                evidence::observed_identity_within(path, false, PROMPT_DIGEST_BYTES)
            } else {
                Some(String::new())
            }
        })
    }

    fn digests(&self, progress: &vm::Progress) -> String {
        let sizes = self.0.iter().map(|path| path.metadata());
        let total = sizes.map(|metadata| metadata.map_or(0, |metadata| metadata.len()));
        progress.start(vm::Phase::StoreDigest, total.sum());
        self.each(|path| {
            Some(if cfg!(unix) {
                evidence::observed_identity(path, false, &mut |read| progress.advance(read))
            } else {
                String::new()
            })
        })
        .expect("a store is read at any length")
    }

    // Evidence can be restored or atomically replaced with the same length and
    // mtime. Unix identity includes change time and a content hash so a
    // same-size rewrite still misses the cache when ctime does not advance.
    // The hash is not taken through a symlink. Other platforms recompute
    // analysis rather than relying on a weaker key.
    fn each(&self, identity: impl Fn(&Path) -> Option<String>) -> Option<String> {
        let etags = self
            .0
            .iter()
            .map(|path| Some(evidence::resource_etag(path, &identity(path)?)));
        Some(etags.collect::<Option<Vec<_>>>()?.join(":"))
    }
}

/// The stores as a request finds them, without reading a long one.
struct Observed {
    metadata: String,
    digests: Option<String>,
}

impl Observed {
    /// Whether an analysis read these stores. None when only reading a long
    /// store again could tell.
    fn read_by(&self, documents: &VmDocumentsCache) -> Option<bool> {
        match &self.digests {
            Some(digests) => Some(*digests == documents.stores.digests),
            None => (self.metadata != documents.stores.metadata).then_some(false),
        }
    }
}

#[derive(Clone)]
struct Running {
    started: tokio::time::Instant,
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
        let asked = tokio::time::Instant::now();
        let deadline = wait.map(|wait| asked + wait);
        let ready = |documents: &Arc<VmDocumentsCache>, current: bool| {
            Ok(VmRead::Ready {
                documents: documents.clone(),
                store_changed: !current,
            })
        };
        loop {
            let mut stores = self.observed_stores();
            let mut running = {
                let mut state = self.vm_documents.state();
                if let Some(cached) = &state.cached
                    && cfg!(unix)
                    && stores.read_by(cached) == Some(true)
                {
                    let answer = ready(cached, true);
                    state.unread = None;
                    return answer;
                }
                if wait.is_some()
                    && let Some(outcome) = &state.unread
                {
                    let answer = match outcome {
                        Ok(documents) => stores
                            .read_by(documents)
                            .map(|current| ready(documents, current)),
                        Err(error) => Some(Err(error.clone())),
                    };
                    if let Some(answer) = answer {
                        state.unread = None;
                        return answer;
                    }
                }
                let cached = state.cached.clone();
                state
                    .running
                    .get_or_insert_with(|| self.analyze(&stores, cached))
                    .clone()
            };
            let ended = running.done.wait_for(Option::is_some);
            let outcome = match deadline {
                None => ended.await,
                Some(deadline) => match tokio::time::timeout_at(deadline, ended).await {
                    Ok(ended) => ended,
                    Err(_) => {
                        let mut progress = running.progress.value();
                        let elapsed = running.started.elapsed();
                        progress["elapsed_ms"] = json!(elapsed.as_millis() as u64);
                        return Ok(VmRead::Running(progress));
                    }
                },
            }
            .map_err(|_| Error::new(500, "The VM analysis stopped before it ended"))?
            .clone()
            .expect("an ended analysis");
            self.vm_documents.state().unread = None;
            let documents = outcome?;
            if running.started >= asked {
                return ready(&documents, true);
            }
            // An analysis another request started can have read the stores
            // before this one was sent, so one that is not current is made anew.
            if stores.digests.is_none() {
                stores = self.observed_stores();
            }
            match stores.read_by(&documents) {
                Some(true) if cfg!(unix) || wait.is_some() => return ready(&documents, true),
                Some(false) if wait.is_some() => return ready(&documents, false),
                _ => {}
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

    fn analyzed_stores(&self) -> Stores {
        let artifacts = &self.options.artifacts;
        Stores([
            artifacts.join("manifest.jsonl"),
            self.options.store.clone(),
            artifacts.join(vm::capture_mode::FILE_NAME),
        ])
    }

    fn observed_stores(&self) -> Observed {
        let stores = self.analyzed_stores();
        Observed {
            metadata: stores.metadata(),
            digests: stores.prompt_digests(),
        }
    }

    /// Starts an analysis no request can end. When it first has to read a long
    /// store to know that `cached` is of the same stores, that is its answer.
    fn analyze(&self, observed: &Observed, cached: Option<Arc<VmDocumentsCache>>) -> Running {
        let progress = Arc::new(vm::Progress::default());
        if observed.digests.is_some() {
            progress.start(vm::Phase::ArtifactManifest, 0);
        }
        let (sender, done) = watch::channel(None);
        let running = Running {
            started: tokio::time::Instant::now(),
            progress: progress.clone(),
            done,
        };
        let (io, state) = (self.io.clone(), self.vm_documents.clone());
        let (root, store) = (self.options.artifacts.clone(), self.options.store.clone());
        let (stores, prompt) = (self.analyzed_stores(), observed.digests.clone());
        tokio::spawn(async move {
            let analysis = async {
                let permit = io
                    .acquire_owned()
                    .await
                    .map_err(|_| Error::new(503, "Evidence reader is unavailable"))?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let signature = Signature {
                        metadata: stores.metadata(),
                        digests: prompt.unwrap_or_else(|| stores.digests(&progress)),
                    };
                    if let Some(cached) = cached
                        && cfg!(unix)
                        && cached.stores.digests == signature.digests
                    {
                        return Ok(cached);
                    }
                    let documents = vm::store_documents_reporting(&root, &store, &progress)?;
                    Ok(Arc::new(VmDocumentsCache {
                        stores: signature,
                        analysis: Arc::new(documents.analysis),
                        opcode_workspace: documents.opcode_workspace,
                        host_links: documents.host_links,
                    }))
                })
                .await
                .map_err(|error| Error::new(500, error.to_string()))?
            };
            let outcome: Outcome = analysis.await;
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
}
