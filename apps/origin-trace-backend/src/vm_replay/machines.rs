//! The machines that were read last, and the searches that find out what they are.
//!
//! A search takes seconds when a page keeps much beside its machine. Those that ask for
//! the same one wait for the same search, no reader slot is held meanwhile, and when the
//! last of them went away the search ends.
use super::{Asked, STATES, open_file, read_report};
use crate::{
    error::{Code, Error, Result},
    recording_stream::replays,
    vm_state::{file::Unread, finder::Chosen, machine, model, view::Open},
};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Semaphore, watch};

/// Machines kept open. Each holds its run in memory.
const KEPT: usize = 4;
/// Searches that run at once. More of them wait for one to end.
const SEARCHES: usize = 2;

/// One file as it was when it was read: another one in its place is read again.
type Stamp = (u64, u64, i64, i64);

pub type Found = std::result::Result<Arc<Open>, String>;

pub struct Search {
    found: watch::Sender<Option<Found>>,
    ended: AtomicBool,
}

struct Kept {
    asked: Asked,
    stamp: Stamp,
    search: Arc<Search>,
    /// Those that wait for it now.
    callers: usize,
}

type All = Arc<Mutex<Vec<Kept>>>;

pub struct Machines {
    kept: All,
    searches: Arc<Semaphore>,
}

impl Default for Machines {
    fn default() -> Self {
        Self {
            kept: All::default(),
            searches: Arc::new(Semaphore::new(SEARCHES)),
        }
    }
}

/// One that waits for a search.
pub struct Caller {
    kept: All,
    search: Arc<Search>,
}

impl Caller {
    /// Waits until it is known what the machine is.
    pub async fn found(self) -> Result<Arc<Open>> {
        let mut found = self.search.found.subscribe();
        let found = found.wait_for(Option::is_some).await;
        let found = found.expect("the search is held here").clone();
        found
            .expect("just waited for")
            .map_err(|why| Error::new(422, why).with_code(Code::InvalidRequest))
    }
}

#[cfg(test)]
impl Caller {
    pub fn is_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.search, &other.search)
    }

    pub fn search(&self) -> Arc<Search> {
        self.search.clone()
    }
}

#[cfg(test)]
impl Search {
    pub fn found(&self) -> Option<Found> {
        self.found.borrow().clone()
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        let mut kept = self.kept.lock().unwrap();
        let own = |one: &Kept| Arc::ptr_eq(&one.search, &self.search);
        let Some(at) = kept.iter().position(own) else {
            return;
        };
        kept[at].callers -= 1;
        if kept[at].callers == 0 && self.search.found.borrow().is_none() {
            self.search.ended.store(true, Ordering::Relaxed);
            kept.remove(at);
        }
    }
}

impl Machines {
    /// Asks for one site of a replay: the machine that was read before, the search that
    /// runs for it, or a new one. It reads a few files and is called where that is fine,
    /// inside of the runtime.
    pub fn ask(&self, session: &Path, asked: &Asked) -> Result<Caller> {
        let (folder, _) = replays::open(session, asked.replay)
            .map_err(|error| Error::new(404, error.message).with_code(Code::InvalidRequest))?;
        let missing = |_| {
            Error::new(
                404,
                format!(
                    "Replay {} followed no dispatcher, so it has no states",
                    asked.replay
                ),
            )
        };
        let file = open_file(&folder.join(STATES)).map_err(missing)?;
        let seen = file.metadata()?;
        let stamp = (seen.ino(), seen.len(), seen.mtime(), seen.mtime_nsec());
        let mut kept = self.kept.lock().unwrap();
        let known = kept
            .iter()
            .position(|one| one.asked == *asked && one.stamp == stamp);
        let mut one = match known {
            Some(at) => kept.remove(at),
            None => Kept {
                asked: asked.clone(),
                stamp,
                search: self.begin(file, folder, asked.clone()),
                callers: 0,
            },
        };
        one.callers += 1;
        let search = one.search.clone();
        kept.push(one);
        // One that is waited for stays, or its callers could not end it.
        while kept.len() > KEPT
            && let Some(at) = kept.iter().position(|one| one.callers == 0)
        {
            kept.remove(at);
        }
        drop(kept);
        Ok(Caller {
            kept: self.kept.clone(),
            search,
        })
    }

    fn begin(&self, file: File, folder: PathBuf, asked: Asked) -> Arc<Search> {
        let search = Arc::new(Search {
            found: watch::Sender::new(None),
            ended: AtomicBool::new(false),
        });
        let (own, searches) = (search.clone(), self.searches.clone());
        tokio::spawn(async move {
            let _place = searches.acquire_owned().await;
            let looking = own.clone();
            let look = move || look(file, &folder, &asked, &looking.ended);
            let found = tokio::task::spawn_blocking(look).await;
            let found = found.unwrap_or_else(|_| {
                Err("The search for what this machine is ended before it was done".into())
            });
            own.found.send_replace(Some(found));
        });
        search
    }

    /// Drops what was read of replays that are gone.
    pub fn keep_only(&self, replays: &[Value]) {
        let there = |number: u64| replays.iter().any(|one| one["replay"]["number"] == number);
        self.drop_all(|one| !there(one.asked.replay));
    }

    /// Drops what was read, so that the files behind it can be removed.
    pub fn forget(&self) {
        self.drop_all(|_| true);
    }

    fn drop_all(&self, is_gone: impl Fn(&Kept) -> bool) {
        self.kept.lock().unwrap().retain(|one| {
            let gone = is_gone(one);
            if gone {
                one.search.ended.store(true, Ordering::Relaxed);
            }
            !gone
        });
    }
}

/// A file that has no more to give once a search is ended.
struct Until<'a, R>(R, &'a AtomicBool);

impl<R: Read> Read for Until<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Relaxed) {
            return Err(io::Error::other(ENDED));
        }
        self.0.read(buffer)
    }
}

/// Read by those that still wait: the others are gone.
const ENDED: &str = "This replay was removed before it was known what its machine is";

fn look(file: File, folder: &Path, asked: &Asked, ended: &AtomicBool) -> Found {
    let read =
        machine::read(Until(file, ended), asked.site).map_err(|error: Unread| error.to_string())?;
    let machine = read.filter(|machine| machine.steps() > 0).ok_or_else(|| {
        let report = read_report(&folder.join("replay.json")).unwrap_or_default();
        let why = report["values"]["sites"][asked.site as usize]["problem"].as_str();
        let why = why
            .filter(|why| !why.is_empty())
            .map_or(String::new(), |why| format!(": {why}"));
        format!("This replay has no states of site {}{why}", asked.site)
    })?;
    if machine.site.wasm && (asked.program.is_some() || asked.operation_offset.is_some()) {
        return Err("A machine in WebAssembly has its program where the position points; choose the position alone".into());
    }
    let cell = |id: &Option<String>| match id {
        None => Ok(None),
        Some(id) => model::parse_id(&machine, id)
            .map(Some)
            .ok_or_else(|| format!("This machine has no cell {id}")),
    };
    let chosen = Chosen {
        position: cell(&asked.position)?,
        program: cell(&asked.program)?.map(|cell| cell.0),
        offset: asked.operation_offset,
    };
    let open = Open::search(machine, chosen, ended).ok_or(ENDED)?;
    Ok(Arc::new(open))
}
