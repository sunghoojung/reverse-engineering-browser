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
mod machines;
mod recipe;
mod session;
#[cfg(test)]
mod tests;

use crate::{
    config::Options,
    error::{Error, Result},
    recording_stream::{
        replays::{self, FOLLOWED},
        service::Service,
    },
};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

pub use job::{Jobs, Only, Start};
pub use launch::Tools;
pub use machines::Machines;

pub const STATES: &str = "states.bin";
/// `replay.json` and `followed.json` hold counts and names.
const MOST_REPORT: u64 = 16 << 20;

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
        out.push(json!({
            "replay": replay, "states_bytes": size.len(), "search": known["search"],
            "sites": sites.collect::<Vec<_>>(),
        }));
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
        self.machines.forget();
        self.jobs.shut();
    }
}

fn session(options: &Options) -> Option<PathBuf> {
    options.store.parent().map(PathBuf::from)
}
