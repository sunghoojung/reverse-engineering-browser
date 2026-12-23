//! Offline execution of one function of a captured WebAssembly module.
//!
//! This is the only place captured code runs, and it runs only on an explicit
//! confirmed request: never automatically, never from an analysis. The module
//! bytes are verified against their manifest SHA-256 and executed by `wasmi`,
//! a pure interpreter with fuel metering and no JIT, inside this process.
//! Every import is a stub defined here, so the module reaches no
//! filesystem, network, clock, randomness or other host state: an import
//! returns only values the request supplied, and otherwise traps. Every call
//! a stub receives is recorded in the result.
//!
//! The interpreter's public API reaches functions only by export name and runs
//! a start function inside instantiation, where no deadline can stop it. So the
//! module is rewritten before compilation: the start section is dropped, and
//! the target function, the start function and memory 0 receive private export
//! names. A request may also name instructions to observe, and the copy then
//! calls the runner before each. The original bytes, their SHA-256 and every
//! byte offset this result reports stay those of the captured artifact. A run is a derived experiment record stored beside the
//! other experiment outputs, never captured evidence.
mod execute;
mod host;
mod observe;
mod request;
mod rewrite;
mod store;
#[cfg(test)]
mod tests;
mod values;

use crate::{
    error::{Code, Error, Result},
    evidence,
};
use execute::execute;
pub use request::{Limits, Request};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use store::{checked, decode, nonce, persist, snapshot_page, store_path, unreadable};
use tokio::sync::Semaphore;

pub const SCHEMA: &str = "wasm-run-v1";
const STORE_SCHEMA: &str = "reb-wasm-runs-v1";
/// Wasm itself allows 1,000 parameters and results per function type.
const MAX_VALUES: usize = 1000;
/// Memory is written before the call and read after it as often and as much
/// as the request asks, each write and read within the instance's memory.
/// A run stores the bytes its reads cover once, and `get_wasm_run_memory`
/// reads one read in pages.
///
/// Import calls are recorded as the run makes them, each with every argument
/// and result, and only the first 256 are kept: the record is built in memory
/// while the module runs, and a loop of import calls can make millions of
/// them within its deadline. `import_calls_total` counts every call.
const MAX_RECORDED_CALLS: usize = 256;
/// Rows a run keeps of the instructions a request observes. They are held in
/// memory while the module runs, and a loop makes gigabytes of them within its
/// deadline, so a run that reaches this ends with a status that says so. It is
/// as much as the largest linear memory a run may have.
const MAX_OBSERVED_BYTES: usize = 64 * 1024 * 1024;
/// The longest value literal; a float's shortest round-trip form is at most
/// 24 characters and a v128 34.
const MAX_LITERAL: usize = 64;
/// wasmi builds a constant expression as nested closures, one level per
/// operator, and evaluates and drops it recursively. Real modules use one to
/// three operators (a constant, a global, extended-const arithmetic); a long
/// one would overflow the native stack and abort the backend.
const MAX_CONST_OPERATORS: usize = 64;
/// Memories and tables a run instantiates, imported and defined together.
const MAX_MEMORIES: u32 = 16;
/// Element segment items across the module. Instantiation materializes every
/// item, active or passive, and cannot be interrupted, so this bounds it: about
/// 5.6 million items took 4.5 s past a 50 ms deadline. Large real tables hold
/// tens of thousands.
const MAX_ELEMENT_ITEMS: u64 = 262_144;
const MAX_TABLES: u32 = 16;
/// Fuel is granted in slices so the wall-clock deadline is checked between
/// them, and every import call checks it too; a slice is well under a
/// millisecond of interpretation.
const FUEL_SLICE: u64 = 100_000;
const MAX_RUNS: usize = 64;
const PAGE: u64 = 65_536;
const INTERPRETER: &str = "wasmi";
const INTERPRETER_VERSION: &str = "2.0.0";

/// Default and maximum for each limit. The maxima bound what the module may
/// use while it runs: linear memory and tables up to 64 MiB and 1,000,000
/// elements in total, and 10 s. A module is validated whole and each function
/// is translated on its first call, so compilation memory follows the
/// functions a run reaches, not the module's size.
const FUEL: (u64, u64) = (100_000_000, 10_000_000_000);
const MEMORY_PAGES: (u64, u64) = (256, 1024);
const TABLE_ELEMENTS: (u64, u64) = (10_000, 1_000_000);
const CALL_DEPTH: (u64, u64) = (1000, 10_000);
const DEADLINE_MS: (u64, u64) = (2000, 10_000);

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Reads the artifact, verifies it, runs it, and builds the derived record
/// and its memory snapshot.
fn run_blocking(
    root: &Path,
    request: &Request,
    limits: Limits,
) -> Result<(Value, Option<Vec<u8>>)> {
    let started = Instant::now();
    let artifact = evidence::find_artifact(root, &request.artifact_id)?;
    if artifact["kind"] != "wasm" {
        return Err(Error::bad("Artifact is not WebAssembly"));
    }
    if artifact["sha256"] != request.sha256.as_str() {
        return Err(Error::conflict(
            "The artifact's SHA-256 differs from the request; nothing ran",
        )
        .with_code(Code::StateConflict));
    }
    // A module of any size is read whole.
    let bytes = evidence::read(root, &artifact)?;
    let (mut record, snapshot) = execute(request, limits, &bytes, started)?;
    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let inputs_digest = request.digest();
    record["schema"] = json!(SCHEMA);
    // A random nonce: an identifier derived from the inputs would let anyone
    // who sees it test guesses at those inputs.
    let (nonce, nonce_source) = nonce();
    record["run_id"] = json!(format!("wr-{}-{nonce}", created.as_millis()));
    record["record_class"] = json!("derived_experiment");
    record["created_at_ms"] = json!(created.as_millis() as u64);
    record["elapsed_ms"] = json!(started.elapsed().as_millis() as u64);
    record["provenance"] = json!({
        "artifact_id": request.artifact_id,
        "module_sha256": request.sha256,
        "module_byte_size": bytes.len(),
        "inputs_digest": inputs_digest,
        "run_id_source": nonce_source,
        "interpreter": {
            "name": INTERPRETER,
            "version": INTERPRETER_VERSION,
            "jit": false,
            "fuel_metering": true,
            "nan_canonicalization": true,
            "proposals": "wasmi defaults plus simd",
        },
        "limits": limits,
        "host_access": "none: every import is a stub; no filesystem, network, clock, randomness or host object is reachable",
        "rewrite": if request.observe.is_some() {
            "start section dropped; private exports added for the target, the start function when run, and memory 0; a call to the runner added before each observed instruction"
        } else {
            "start section dropped; private exports added for the target, the start function when run, and memory 0"
        },
    });
    record["request"] = serde_json::to_value(request)?;
    record["notice"] = json!(
        "Captured code ran offline in a local interpreter with every import stubbed. This result describes these inputs only and is a derived experiment record, not captured evidence."
    );
    // Records are kept whole. Earlier builds trimmed one to fit what reb-api
    // mcp inlines and listed the steps here.
    record["size_trimmed"] = json!([]);
    Ok((record, snapshot))
}

pub struct Runs {
    root: PathBuf,
    permit: Arc<Semaphore>,
}
impl Runs {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            permit: Arc::new(Semaphore::new(1)),
        }
    }
    /// One run at a time per backend; a later request waits its turn, and one
    /// that goes away while waiting has run nothing. Once admitted, HTTP
    /// cancellation does not cancel the run or its persistence; the deadline
    /// ends it.
    pub async fn run(&self, (request, limits): (Request, Limits)) -> Result<Value> {
        let permit = self
            .permit
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::new(503, "The WASM runner is unavailable"))?;
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let (mut record, snapshot) = run_blocking(&root, &request, limits)?;
            checked(&record)?;
            record["store_notice"] = Value::Null;
            // A record of any size is stored, so the only reason it is not
            // is a storage failure.
            match persist(&root, &record, snapshot.as_deref()) {
                Ok(notice) => {
                    record["stored"] = json!(true);
                    record["store_error"] = Value::Null;
                    record["store_notice"] = json!(notice);
                }
                Err(error) => {
                    record["stored"] = json!(false);
                    record["store_error"] = json!(error.message);
                }
            }
            Ok(record)
        })
        .await
        .map_err(|_| Error::new(500, "WASM run task failed"))?
    }
}

/// Stored runs, newest first, optionally for one artifact. Reads only.
pub fn list(root: &Path, artifact_id: Option<&str>, offset: usize, limit: usize) -> Result<Value> {
    let document = decode(
        crate::durable::read_private(&store_path(root), usize::MAX).map_err(|_| unreadable())?,
    )?;
    let matching = document
        .runs
        .iter()
        .rev()
        .filter(|run| artifact_id.is_none_or(|id| run["provenance"]["artifact_id"] == id))
        .collect::<Vec<_>>();
    Ok(json!({
        "schema": "wasm-runs-v1",
        "artifact_id": artifact_id,
        "total": matching.len(),
        "evicted_runs": document.evicted_runs,
        "max_runs": MAX_RUNS,
        "offset": offset,
        "next_offset": (matching.len() > offset + limit).then_some(offset + limit),
        "runs": matching.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
    }))
}

/// One page of one stored run's memory read: `length` bytes from `start`
/// within the read, as hex. A read of any size is read whole through these
/// pages, so its record stays small. A page is not checked against the read's
/// SHA-256, which covers the whole read; the snapshot's size is. Reads only.
pub fn memory(root: &Path, run_id: &str, read: usize, start: u64, length: u64) -> Result<Value> {
    let document = decode(
        crate::durable::read_private(&store_path(root), usize::MAX).map_err(|_| unreadable())?,
    )?;
    let unavailable = |message: &str| Error::new(404, message).with_code(Code::TargetUnavailable);
    let run = document
        .runs
        .iter()
        .find(|run| run["run_id"] == run_id)
        .ok_or_else(|| unavailable("No stored WASM run has this run_id"))?;
    let observed = Some(&run["observed"]).filter(|rows| rows["read"].as_u64() == Some(read as u64));
    let entry = observed
        .or_else(|| run["memory_reads"].get(read))
        .ok_or_else(|| unavailable("The run made no memory read with this index"))?;
    if observed.is_none() && entry["status"] != "read" {
        return Err(unavailable(
            "This memory read was out of bounds or had no memory, so it holds no bytes",
        ));
    }
    // Observed rows are not a place in memory 0.
    let offset = match observed {
        Some(_) => 0,
        None => entry["offset"].as_u64().ok_or_else(unreadable)?,
    };
    let total = entry["length"].as_u64().ok_or_else(unreadable)?;
    if start > total {
        return Err(Error::bad("start is past the end of the memory read"));
    }
    let end = total.min(start.saturating_add(length));
    // Records stored before snapshots carry their bytes inline as hex.
    let hex = if let Some(hex) = entry["hex"].as_str() {
        hex.get(start as usize * 2..end as usize * 2)
            .ok_or_else(unreadable)?
            .to_owned()
    } else if let Some(rows) = observed {
        let at = rows["at"].as_u64().ok_or_else(unreadable)?;
        if total == 0 {
            String::new()
        } else {
            let size = run["memory_snapshot"]["byte_size"].as_u64();
            snapshot_page(root, run_id, size, at + start, end - start)?
        }
    } else {
        let snapshot = &run["memory_snapshot"];
        let range = snapshot["ranges"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|range| {
                let (Some(from), Some(size)) = (range["offset"].as_u64(), range["length"].as_u64())
                else {
                    return false;
                };
                from <= offset && offset + total <= from + size
            })
            .ok_or_else(unreadable)?;
        let at = range["at"].as_u64().ok_or_else(unreadable)?
            + (offset - range["offset"].as_u64().unwrap_or(0))
            + start;
        snapshot_page(
            root,
            run_id,
            snapshot["byte_size"].as_u64(),
            at,
            end - start,
        )?
    };
    Ok(json!({
        "schema": "wasm-run-memory-v1",
        "run_id": run_id,
        "read": read,
        "memory_offset": offset,
        "sha256": entry["sha256"],
        "total": total,
        "start": start,
        "length": end - start,
        "hex": hex,
        "next_start": (end < total).then_some(end),
    }))
}
