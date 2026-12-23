//! The states of the guest VMs of a session: starts the replays that write them,
//! and keeps what is read of them open.
//!
//! A replay runs the recorded code again, so nothing here starts one but a request
//! that says so ([`Jobs::start`]), and it runs through `tools/replay-recording.py`,
//! which takes the network and the rest of the machine away from it. What the
//! replay wrote is read by [`Machines`], and by nothing else than a request.
mod job;
mod kept;
mod launch;
mod recipe;
mod session;
#[cfg(test)]
mod tests;

use crate::{
    config::Options,
    error::{Code, Error, Result},
    recording_stream::{
        replays::{self, FOLLOWED},
        service::Service,
    },
    vm_state::{finder::Chosen, machine, model, view::Open},
};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

pub use job::{Jobs, Only, Start};
pub use launch::Tools;

pub const STATES: &str = "states.bin";
/// `replay.json` and `followed.json` hold counts and names.
const MOST_REPORT: u64 = 16 << 20;
/// Machines kept open. Each holds its run in memory.
const KEPT: usize = 4;

/// Opens a file of a replay's folder. The program that wrote it ran recorded code,
/// so a link or a pipe in its place is not followed.
fn open_file(path: &Path) -> std::io::Result<File> {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

fn read_report(path: &Path) -> Option<Value> {
    let mut bytes = Vec::new();
    open_file(path)
        .ok()?
        .take(MOST_REPORT)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Which machine, and how it is read.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Asked {
    pub replay: u64,
    pub site: u64,
    /// The cell the researcher says is the position, and the place of the program.
    pub position: Option<String>,
    pub program: Option<String>,
    /// How far from where the position points the operation is.
    pub operation_offset: Option<i64>,
}

/// One file as it was when it was read: another one in its place is read again.
type Stamp = (u64, u64, i64, i64);

type Slot = Arc<OnceLock<std::result::Result<Arc<Open>, String>>>;

/// The machines that were read last.
#[derive(Default)]
pub struct Machines {
    kept: Mutex<Vec<(Asked, Stamp, Slot)>>,
}

impl Machines {
    /// Reads the states of one site of a replay, or gives what was read before.
    pub fn open(&self, session: &Path, asked: &Asked) -> Result<Arc<Open>> {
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
        let found = file.metadata()?;
        let stamp = (found.ino(), found.len(), found.mtime(), found.mtime_nsec());
        let slot = {
            let mut kept = self.kept.lock().unwrap();
            let at = kept
                .iter()
                .position(|(one, seen, _)| one == asked && *seen == stamp);
            let one = match at {
                Some(at) => kept.remove(at),
                None => (asked.clone(), stamp, Slot::default()),
            };
            let slot = one.2.clone();
            kept.push(one);
            if kept.len() > KEPT {
                kept.remove(0);
            }
            slot
        };
        // Two requests for one machine read it once: the second waits here.
        let read = slot.get_or_init(|| {
            let read = machine::read(file, asked.site).map_err(|error| error.to_string())?;
            let machine = read
                .filter(|machine| machine.steps() > 0)
                .ok_or_else(|| {
                    let report = read_report(&folder.join("replay.json")).unwrap_or_default();
                    let why = report["values"]["sites"][asked.site as usize]["problem"].as_str();
                    let why = why.filter(|why| !why.is_empty()).map_or(String::new(), |why| format!(": {why}"));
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
            Ok(Arc::new(Open::new(machine, chosen)))
        });
        read.clone()
            .map_err(|why| Error::new(422, why).with_code(Code::InvalidRequest))
    }

    /// Drops what was read of replays that are gone.
    pub fn keep_only(&self, replays: &[Value]) {
        let there = |number: u64| replays.iter().any(|one| one["replay"]["number"] == number);
        self.kept.lock().unwrap().retain(|one| there(one.0.replay));
    }

    /// Drops what was read, so that the files behind it can be removed.
    pub fn forget(&self) {
        self.kept.lock().unwrap().clear();
    }
}

/// The replays of a session that have states, each with the dispatchers it followed.
pub fn list(session: &Path) -> Result<Vec<Value>> {
    let replays = replays::list(session).map_err(|error| Error::new(500, error.to_string()))?;
    let mut out = Vec::new();
    for replay in replays {
        let folder = session
            .join(replays::FOLDER)
            .join(replay.number.to_string());
        let Some(size) = open_file(&folder.join(STATES))
            .ok()
            .and_then(|file| file.metadata().ok())
        else {
            continue;
        };
        let report = read_report(&folder.join("replay.json")).unwrap_or_default();
        let known = read_report(&folder.join(FOLLOWED)).unwrap_or_default();
        let recipe = read_report(&folder.join("input-values.json")).unwrap_or_default();
        // The sites of a recipe are numbered from 0, those in JavaScript first.
        let sites = ["javascript", "wasm"].into_iter().flat_map(|kind| {
            let sites = recipe[kind].as_array().cloned().unwrap_or_default();
            sites.into_iter().map(move |site| (kind, site))
        });
        let told = &report["values"]["sites"];
        let sites = sites.enumerate().filter(|(_, (_, site))| !site["follow"].is_null()).map(|(nth, (kind, site))| {
            let (told, known) = (&told[nth], &known["sites"][nth]);
            // The program writes -1 for a place it did not come to.
            let offset = told["offset"].as_u64();
            json!({
                "site": nth,
                "language": if kind == "wasm" { "webassembly" } else { "javascript" },
                "found": told["found"], "offset": offset,
                "steps": told["states"], "followed": told["followed"], "left_out": told["left_out"],
                "most_steps": site["follow"]["most_steps"],
                "problem": told["problem"].as_str().filter(|why| !why.is_empty()),
                "dispatcher": known["dispatcher"], "verdict": known["verdict"], "sure": known["sure"],
                "note": known["note"],
                "sha256": site["module_sha256"].as_str().or(site["site"]["source_sha256"].as_str()),
            })
        });
        out.push(json!({"replay": replay, "states_bytes": size.len(), "sites": sites.collect::<Vec<_>>()}));
    }
    Ok(out)
}

/// Everything the routes need.
pub struct VmReplay {
    pub machines: Machines,
    pub jobs: Jobs,
}

impl VmReplay {
    pub fn new(options: &Options, recordings: Arc<Service>) -> Self {
        Self {
            machines: Machines::default(),
            jobs: Jobs::new(Tools::new(options), session(options), recordings),
        }
    }

    /// Ends the job that runs. Another can be started.
    pub fn stop(&self) {
        self.jobs.close();
    }

    /// Ends the job that runs, and starts no other: the backend closes.
    pub fn shut(&self) {
        self.jobs.shut();
    }
}

fn session(options: &Options) -> Option<PathBuf> {
    options.store.parent().map(PathBuf::from)
}
