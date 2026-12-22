//! The folder of module files: the cached read every join uses, the write
//! several agents share, and the import of names saved before this store
//! existed.
use super::{
    Edit, FOLDER_SUFFIX, MAX_MODULE_BYTES, MAX_MODULES, Module, Outcome, over_limit, parse,
    serialize,
};
use crate::{
    durable,
    error::{Code, Error, Result},
    wasm_names::{self, Fingerprint, Legacy, Status, fingerprint},
    workspace,
    workspace_lease::Lease,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// How long a write waits for another process that holds the same file. The
/// holder keeps it for one read, one write and two synchronizations.
const LEASE_WAIT: Duration = Duration::from_secs(10);
const LEASE_RETRY: Duration = Duration::from_millis(5);
/// A file this version wrote is at most its weight and a header.
const MAX_FILE_BYTES: usize = MAX_MODULE_BYTES + 4096;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What one module's file gave: its annotations, or None when it is malformed
/// or could not be read safely.
type Loaded = Option<Arc<Module>>;

/// Every module's annotations at one moment, names still in the evidence-names
/// document included. The same `Arc` is returned until a file changes.
#[derive(Debug, Default)]
pub struct Names {
    modules: HashMap<String, Slot>,
    /// Set when the evidence-names document cannot be read, so names saved
    /// there by an earlier version are missing here.
    legacy: Option<Status>,
}
#[derive(Debug)]
struct Slot {
    module: Loaded,
    /// Changes whenever anything this slot shows may have changed.
    tag: String,
}
/// One module of [`Names`].
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub status: Status,
    pub module: Option<&'a Module>,
}
impl Names {
    pub fn view(&self, sha256: &str) -> View<'_> {
        match self.modules.get(sha256) {
            None => View {
                status: Status::None,
                module: None,
            },
            Some(slot) => View {
                status: if slot.module.is_some() {
                    Status::Ready
                } else {
                    Status::Malformed
                },
                module: slot.module.as_deref(),
            },
        }
    }
    pub fn module(&self, sha256: &str) -> Option<&Module> {
        self.view(sha256).module
    }
    /// The researcher name of one function.
    pub fn function(&self, sha256: &str, function: u32) -> Option<&str> {
        self.module(sha256)?.name(function)
    }
    /// Whether any read would change: the unannotated path skips every join.
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
    /// Modules whose file is malformed, so nothing of theirs is joined.
    pub(crate) fn unreadable(&self) -> usize {
        self.modules
            .values()
            .filter(|slot| slot.module.is_none())
            .count()
    }
    pub(crate) fn unusable_document(&self) -> Option<Status> {
        self.legacy
    }
    /// Every module with a file or an annotation: digest, tag and content.
    pub(super) fn each(&self) -> impl Iterator<Item = (&str, &str, Option<&Module>)> {
        self.modules
            .iter()
            .map(|(sha, slot)| (sha.as_str(), slot.tag.as_str(), slot.module.as_deref()))
    }
    #[cfg(test)]
    pub(crate) fn of(modules: Vec<(String, Module)>) -> Self {
        Self {
            modules: modules
                .into_iter()
                .map(|(sha, module)| {
                    let slot = Slot {
                        module: Some(Arc::new(module)),
                        tag: String::new(),
                    };
                    (sha, slot)
                })
                .collect(),
            legacy: None,
        }
    }
}

#[derive(Default)]
struct Cache {
    legacy: Option<(Fingerprint, Arc<Legacy>)>,
    /// The library could not be read, which says nothing about its content, so
    /// the next call reads it again.
    legacy_failed: bool,
    /// A file that could not be read is kept without a state, for the same
    /// reason.
    files: HashMap<String, (Fingerprint, Loaded)>,
    names: Option<Arc<Names>>,
}

/// One write waiting for its module: whoever holds the turn commits every
/// waiting write of the module in one file replacement and leaves each its
/// outcome, so eight writers cost about one synchronization, not eight.
struct Job {
    edits: Vec<Edit>,
    done: Mutex<Option<Result<Applied>>>,
}
#[derive(Default)]
struct Writer {
    waiting: Mutex<Vec<Arc<Job>>>,
    turn: Mutex<()>,
}
/// What a write did, one outcome per edit in order.
#[derive(Clone, Debug)]
pub struct Applied {
    pub revision: u64,
    pub outcomes: Vec<Outcome>,
}

pub struct Store {
    folder: PathBuf,
    analyst: Arc<workspace::Store>,
    cache: Mutex<Cache>,
    writers: Mutex<HashMap<String, Arc<Writer>>>,
    importing: Mutex<()>,
    /// Runs once in the next import, after it read the library.
    #[cfg(test)]
    pub(super) after_load: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Store {
    pub fn new(analyst: Arc<workspace::Store>) -> Self {
        let mut folder = analyst.path.as_os_str().to_os_string();
        folder.push(FOLDER_SUFFIX);
        Self {
            folder: folder.into(),
            analyst,
            cache: Mutex::default(),
            writers: Mutex::default(),
            importing: Mutex::default(),
            #[cfg(test)]
            after_load: Mutex::default(),
        }
    }
    pub fn file_name(sha256: &str) -> String {
        format!("{sha256}.json")
    }
    fn path(&self, sha256: &str) -> PathBuf {
        self.folder.join(Self::file_name(sha256))
    }
    /// The modules that have a file. A name that is not a digest is not one.
    fn listed(&self) -> Vec<String> {
        std::fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let sha = name.to_str()?.strip_suffix(".json")?;
                wasm_names::is_hash(sha).then(|| sha.to_owned())
            })
            .collect()
    }

    /// The current annotations. While nothing changed this costs one folder
    /// listing and one `stat` per module, and no file is read.
    pub fn names(&self) -> Arc<Names> {
        let mut cache = lock(&self.cache);
        let mut changed = cache.names.is_none();
        // Each state is taken before its file is read, so a write racing the
        // read leaves a stale state and the next call reads again.
        let state = fingerprint(&self.analyst.path);
        if cache.legacy_failed || cache.legacy.as_ref().is_none_or(|(old, _)| *old != state) {
            let library = self.analyst.load();
            cache.legacy_failed = library.is_err();
            let legacy = library.map_or_else(
                |_| Legacy::unavailable(),
                |library| wasm_names::legacy_of(&library),
            );
            cache.legacy = Some((state, Arc::new(legacy)));
            changed = true;
        }
        let listed = self.listed();
        let before = cache.files.len();
        cache.files.retain(|sha, _| listed.contains(sha));
        changed |= cache.files.len() != before;
        for sha in listed {
            let path = self.path(&sha);
            let state = fingerprint(&path);
            if state.is_some() && cache.files.get(&sha).is_some_and(|(old, _)| *old == state) {
                continue;
            }
            let too_long = state.is_some_and(|(_, _, bytes, _, _)| bytes > MAX_FILE_BYTES as u64);
            let entry = match durable::read_private(&path, MAX_FILE_BYTES) {
                // Removed since the listing.
                Ok(None) => continue,
                Ok(Some(bytes)) => (state, parse(&bytes, &sha).map(Arc::new)),
                Err(_) if too_long => (state, None),
                Err(_) => (None, None),
            };
            cache.files.insert(sha, entry);
            changed = true;
        }
        if changed {
            cache.names = Some(Arc::new(join(&cache)));
        }
        cache.names.clone().expect("names were just joined")
    }

    /// Changes only the entries `edits` names. Edits of other entries, from
    /// this or any other process, are never lost and never a reason to refuse:
    /// the write waits for them and applies to what they left.
    pub fn apply(&self, sha256: &str, edits: Vec<Edit>) -> Result<Applied> {
        let writer = lock(&self.writers)
            .entry(sha256.to_owned())
            .or_default()
            .clone();
        let job = Arc::new(Job {
            edits,
            done: Mutex::new(None),
        });
        lock(&writer.waiting).push(job.clone());
        let _turn = lock(&writer.turn);
        // An earlier turn may have committed this write with its own.
        if let Some(result) = lock(&job.done).take() {
            return result;
        }
        let batch = std::mem::take(&mut *lock(&writer.waiting));
        match self.commit(sha256, &batch) {
            Ok(applied) => {
                for (job, applied) in batch.iter().zip(applied) {
                    *lock(&job.done) = Some(Ok(applied));
                }
            }
            Err(error) => {
                for job in &batch {
                    *lock(&job.done) = Some(Err(error.clone()));
                }
            }
        }
        lock(&job.done)
            .take()
            .unwrap_or_else(|| Err(Error::new(500, "The annotation write did not run")))
    }

    /// What `apply` would do now, writing nothing.
    pub fn preview(&self, sha256: &str, edits: &[Edit]) -> Result<Vec<Outcome>> {
        let names = self.names();
        let view = names.view(sha256);
        if view.status == Status::Malformed {
            return Err(malformed(sha256));
        }
        let mut module = view.module.cloned().unwrap_or_default();
        Ok(edits.iter().map(|edit| module.apply(edit)).collect())
    }

    fn commit(&self, sha256: &str, batch: &[Arc<Job>]) -> Result<Vec<Applied>> {
        self.import()?;
        self.replace(sha256, |module| {
            batch
                .iter()
                .map(|job| job.edits.iter().map(|edit| module.apply(edit)).collect())
                .collect::<Vec<Vec<Outcome>>>()
        })
        .map(|(revision, outcomes)| {
            outcomes
                .into_iter()
                .map(|outcomes| Applied { revision, outcomes })
                .collect()
        })
    }

    /// One read, change and publication of a module's file under its lease.
    /// A change that leaves the module as it was writes nothing.
    fn replace<T>(&self, sha256: &str, change: impl FnOnce(&mut Module) -> T) -> Result<(u64, T)> {
        let path = self.path(sha256);
        let lease = lease(&path)?;
        let state = fingerprint(&path);
        let cached = lock(&self.cache)
            .files
            .get(sha256)
            .filter(|(old, _)| *old == state && state.is_some())
            .map(|(_, loaded)| loaded.clone());
        let current = match cached {
            Some(loaded) => loaded,
            None => match lease.read(MAX_FILE_BYTES)? {
                Some(bytes) => parse(&bytes, sha256).map(Arc::new),
                None => Some(Arc::default()),
            },
        };
        let Some(current) = current else {
            return Err(malformed(sha256));
        };
        let mut next = Module::clone(&current);
        let result = change(&mut next);
        if next.functions == current.functions {
            return Ok((current.revision, result));
        }
        if current.functions.is_empty() && self.annotated_besides(sha256) >= MAX_MODULES {
            return Err(Error::bad(format!(
                "Annotations cover at most {MAX_MODULES} Wasm modules; nothing was saved"
            ))
            .with_code(Code::ResourceLimit));
        }
        let cleared: BTreeSet<u32> = current
            .functions
            .iter()
            .filter(|(function, entry)| entry.name.is_some() && next.name(**function).is_none())
            .map(|(function, _)| *function)
            .collect();
        if !cleared.is_empty() {
            self.forget(sha256, &cleared)?;
        }
        next.revision += 1;
        let bytes = serialize(&next, sha256)?;
        // The weight of an entry covers its serialized form, so this bound is
        // met before it is reached here.
        if bytes.len() > MAX_FILE_BYTES {
            return Err(over_limit("module_bytes"));
        }
        lease.write(&bytes)?;
        let revision = next.revision;
        // Still under the lease, so the state read here is this write's.
        let state = fingerprint(&path);
        let mut cache = lock(&self.cache);
        cache
            .files
            .insert(sha256.to_owned(), (state, Some(Arc::new(next))));
        cache.names = Some(Arc::new(join(&cache)));
        drop(cache);
        drop(lease);
        Ok((revision, result))
    }

    /// Modules other than this one that hold an annotation, or a file nothing
    /// may overwrite. A module whose last annotation was cleared keeps its
    /// file and its revision, and does not count.
    fn annotated_besides(&self, sha256: &str) -> usize {
        self.names();
        lock(&self.cache)
            .files
            .iter()
            .filter(|(sha, (_, loaded))| {
                *sha != sha256
                    && loaded
                        .as_ref()
                        .is_none_or(|module| !module.functions.is_empty())
            })
            .count()
    }

    /// Drops the evidence-names document's own names for functions whose name
    /// is about to be cleared, so none of them shows once the store's is gone.
    /// Runs under the module's lease and before the module file is written: a
    /// crash in between leaves the store's name, never the hidden one.
    fn forget(&self, sha256: &str, cleared: &BTreeSet<u32>) -> Result<()> {
        let state = fingerprint(&self.analyst.path);
        {
            let cache = lock(&self.cache);
            let known =
                |(old, legacy): &(Fingerprint, Arc<Legacy>)| *old == state && legacy.is_empty();
            if !cache.legacy_failed && cache.legacy.as_ref().is_some_and(known) {
                return Ok(());
            }
        }
        let started = Instant::now();
        loop {
            let library = self.analyst.load()?;
            let legacy = wasm_names::legacy_of(&library);
            let held = legacy
                .modules()
                .get(sha256)
                .is_some_and(|functions| cleared.iter().any(|f| functions.contains_key(f)));
            let keep = |sha: &str, function| sha != sha256 || !cleared.contains(&function);
            let Some(request) = held
                .then(|| wasm_names::without_wasm_names(&library, keep))
                .flatten()
            else {
                return Ok(());
            };
            match self.analyst.replace(&request) {
                Ok(_) => return Ok(()),
                Err(error) if error.status == 409 && started.elapsed() < LEASE_WAIT => {
                    std::thread::sleep(LEASE_RETRY);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Moves Wasm names out of the evidence-names document, where versions
    /// before this store kept them, so each name has one home. Every write
    /// runs it first. The module files are written before the document is, so
    /// a crash between them leaves names in both places and the next write
    /// finishes.
    ///
    /// Two backends may do this at once, so both sides of a name are decided
    /// under its module's lease: a name moves only while the document is still
    /// the one it was read from, and a name is cleared only after `forget`
    /// took it out of the document. An import that read the document before a
    /// clear therefore finds it changed and reads it again.
    ///
    /// A name an old build saved for a function this store already names
    /// differently stays in the document, unshown, until the store's is
    /// cleared: neither is overwritten.
    fn import(&self) -> Result<()> {
        let importable = |names: &Names, legacy: &Legacy| {
            legacy.each().any(|(sha, function, name)| {
                let view = names.view(sha);
                view.status != Status::Malformed
                    && view.module.and_then(|m| m.name(function)) == Some(name)
            })
        };
        // `names()` shows a document name exactly where the store has none.
        let pending = |store: &Self| {
            let names = store.names();
            let legacy = lock(&store.cache).legacy.clone();
            legacy.is_some_and(|(_, legacy)| !legacy.is_empty() && importable(&names, &legacy))
        };
        if !pending(self) {
            return Ok(());
        }
        let _importing = lock(&self.importing);
        let started = Instant::now();
        while pending(self) {
            // Taken before the read, so a change during it is a change.
            let state = fingerprint(&self.analyst.path);
            let library = self.analyst.load()?;
            #[cfg(test)]
            if let Some(run) = lock(&self.after_load).take() {
                run();
            }
            let legacy = wasm_names::legacy_of(&library);
            let mut kept: HashSet<(&str, u32)> = HashSet::new();
            let mut stale = false;
            for (sha, functions) in legacy.modules() {
                let moved = self.replace(sha, |module| {
                    if fingerprint(&self.analyst.path) != state {
                        return None;
                    }
                    let mut shadowed = Vec::new();
                    for (function, name) in functions {
                        let edit = Edit {
                            function: *function,
                            offset: None,
                            field: super::Field::Name,
                            text: name.clone(),
                            expected: Some(String::new()),
                            origin: super::Origin::Moved,
                        };
                        if matches!(
                            module.apply(&edit),
                            Outcome::Conflict { .. } | Outcome::Limit(_)
                        ) {
                            shadowed.push((sha.as_str(), *function));
                        }
                    }
                    Some(shadowed)
                });
                match moved {
                    Ok((_, Some(shadowed))) => kept.extend(shadowed),
                    Ok((_, None)) => {
                        stale = true;
                        break;
                    }
                    // A malformed module file, or one too many modules, keeps
                    // its names in the document.
                    Err(error) if [400, 409].contains(&error.status) => {
                        kept.extend(functions.keys().map(|f| (sha.as_str(), *f)));
                    }
                    Err(error) => return Err(error),
                }
            }
            if stale {
                if started.elapsed() >= LEASE_WAIT {
                    return Err(busy());
                }
                std::thread::sleep(LEASE_RETRY);
                continue;
            }
            let keep = |sha: &str, function| kept.contains(&(sha, function));
            let Some(request) = wasm_names::without_wasm_names(&library, keep) else {
                break;
            };
            match self.analyst.replace(&request) {
                Ok(_) => {}
                // The library changed meanwhile: read it again. The names
                // already moved are found equal and cost no second write.
                Err(error) if error.status == 409 && started.elapsed() < LEASE_WAIT => {
                    std::thread::sleep(LEASE_RETRY);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

pub(super) fn malformed(sha256: &str) -> Error {
    Error::conflict(format!(
        "{} cannot be read: it is malformed, uses an unsupported version or could not be opened. It stays unchanged; nothing was saved",
        Store::file_name(sha256)
    ))
}

fn busy() -> Error {
    Error::new(
        503,
        "Another process kept the annotations busy. Nothing was saved; try again",
    )
    .with_code(Code::Timeout)
}

/// Takes a module file's lease, waiting for a writer in another process. A
/// wait is not a retry of the write: nothing was read or decided yet.
fn lease(path: &std::path::Path) -> Result<Lease> {
    let started = Instant::now();
    loop {
        match Lease::acquire(path) {
            Err(error) if error.status == 409 => {
                if started.elapsed() >= LEASE_WAIT {
                    return Err(busy());
                }
                std::thread::sleep(LEASE_RETRY);
            }
            result => return result,
        }
    }
}

/// The files, with names still in the evidence-names document shown where the
/// store has none.
fn join(cache: &Cache) -> Names {
    let digest = |text: String| hex::encode(&Sha256::digest(text)[..8]);
    let mut modules: HashMap<String, Slot> = cache
        .files
        .iter()
        .map(|(sha, (state, loaded))| {
            let slot = Slot {
                module: loaded.clone(),
                tag: digest(format!("{state:?}")),
            };
            (sha.clone(), slot)
        })
        .collect();
    let mut unavailable = None;
    if let Some((state, legacy)) = &cache.legacy {
        unavailable = legacy.unusable();
        for (sha, functions) in legacy.modules() {
            let slot = modules.entry(sha.clone()).or_insert_with(|| Slot {
                module: Some(Arc::default()),
                tag: String::new(),
            });
            let Some(module) = &mut slot.module else {
                continue;
            };
            let module = Arc::make_mut(module);
            for (function, name) in functions {
                let entry = module.functions.entry(*function).or_default();
                if entry.name.is_none() {
                    entry.name = Some(name.clone());
                }
            }
            slot.tag = digest(format!("{}{state:?}", slot.tag));
        }
    }
    Names {
        modules,
        legacy: unavailable,
    }
}

#[cfg(test)]
mod tests;
