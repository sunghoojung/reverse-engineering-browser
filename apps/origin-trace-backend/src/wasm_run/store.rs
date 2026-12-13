//! The derived run store beside the other experiment outputs: the document
//! and its memory snapshots, random run nonces, moving an unreadable store
//! aside without replacing a file, and the contract check before a record is
//! stored.
use super::{MAX_RUNS, SCHEMA, STORE_SCHEMA};
use crate::{
    error::{Code, Error, Result},
    validation,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document {
    schema: String,
    pub(super) evicted_runs: u64,
    pub(super) runs: Vec<Value>,
}

pub(super) fn store_path(root: &Path) -> PathBuf {
    root.join("analysis/wasm-runs-v1.json")
}

/// The bytes a run's reads cover, named by its run_id, which is `wr-`, decimal
/// milliseconds, `-` and hex digits, so it is always a plain file name.
pub(super) fn snapshot_path(root: &Path, run_id: &str) -> PathBuf {
    root.join("analysis/wasm-run-memory")
        .join(format!("{run_id}.bin"))
}

pub(super) fn decode(bytes: Option<Vec<u8>>) -> Result<Document> {
    let Some(bytes) = bytes else {
        return Ok(Document {
            schema: STORE_SCHEMA.into(),
            evicted_runs: 0,
            runs: Vec::new(),
        });
    };
    let document: Document = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    if document.schema != STORE_SCHEMA
        || document.runs.len() > MAX_RUNS
        || document.runs.iter().any(|run| run["schema"] != SCHEMA)
    {
        return Err(unreadable());
    }
    Ok(document)
}

/// A store that cannot be read is an integrity failure of this backend's own
/// derived records, never a fault in the caller's request.
pub(super) fn unreadable() -> Error {
    Error::new(
        500,
        "The WASM run store analysis/wasm-runs-v1.json is unreadable. The next run moves it aside as wasm-runs-v1.json.unreadable-<time> and starts a new store; to keep the listing working until then, move it aside yourself",
    )
    .with_code(Code::ArtifactIntegrity)
}

/// Where a run's nonce came from, recorded in its provenance.
pub(super) const NONCE_OS: &str = "os_random";
pub(super) const NONCE_FALLBACK: &str = "hashed_fallback";

/// 24 hex digits for a run_id. 96 random bits from the operating system, or, if
/// /dev/urandom cannot be read, two randomly keyed hashes of the time and a
/// counter: still 24 digits and unrelated to the run's inputs, though not
/// cryptographic. The source is returned so the record can say which.
pub(super) fn nonce() -> (String, &'static str) {
    use std::io::Read as _;
    let mut bytes = [0u8; 12];
    let read = std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .is_ok();
    nonce_from(read.then_some(bytes))
}

pub(super) fn nonce_from(os: Option<[u8; 12]>) -> (String, &'static str) {
    if let Some(bytes) = os {
        return (hex::encode(bytes), NONCE_OS);
    }
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let state = std::collections::hash_map::RandomState::new();
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let half = |salt: u8| {
        let mut hasher = state.build_hasher();
        hasher.write_u8(salt);
        hasher.write_u128(nanos);
        hasher.write_u64(count);
        hasher.finish()
    };
    eprintln!("WASM run: /dev/urandom was unreadable; this run_id uses the hashed fallback");
    let digits = format!("{:016x}{:016x}", half(0), half(1));
    (digits[..24].to_owned(), NONCE_FALLBACK)
}

/// Renames `from` to `to` only if `to` does not exist, atomically where the
/// system offers it.
fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let source = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let target = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        #[cfg(target_os = "macos")]
        let status = unsafe {
            libc::renameatx_np(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(target_os = "linux")]
        let status = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        // A hard link fails when the target exists, so nothing is replaced.
        std::fs::hard_link(from, to)?;
        std::fs::remove_file(from)
    }
}

/// Moves an unreadable store aside under a name that does not exist yet, and
/// returns that name. An existing file is never replaced: a name in use gets a
/// counter suffix.
pub(super) fn move_aside(path: &Path, millis: u128) -> Result<String> {
    for attempt in 0..1000u32 {
        let name = if attempt == 0 {
            format!("wasm-runs-v1.json.unreadable-{millis}")
        } else {
            format!("wasm-runs-v1.json.unreadable-{millis}-{attempt}")
        };
        match rename_no_replace(path, &path.with_file_name(&name)) {
            Ok(()) => return Ok(name),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::new(
        500,
        "Could not find a free name to move the unreadable run store aside",
    )
    .with_code(Code::ArtifactIntegrity))
}

/// Keeps the newest runs. A run is derived, not evidence, so the oldest is
/// evicted at capacity with its memory snapshot, and `evicted_runs` counts
/// every eviction. The snapshot is written first, so a stored record always
/// has its bytes. Returns a notice when an unreadable store was moved aside.
/// Its bytes are kept under a new name, never overwritten, and the run that
/// moved it says so.
pub(super) fn persist(
    root: &Path,
    record: &Value,
    snapshot: Option<&[u8]>,
) -> Result<Option<String>> {
    let path = store_path(root);
    let lease = crate::workspace_lease::Lease::acquire(&path)?;
    let (mut document, notice) = match lease.read(usize::MAX).and_then(decode) {
        Ok(document) => (document, None),
        Err(_) => {
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let name = move_aside(&path, millis)?;
            (
                decode(None)?,
                Some(format!(
                    "The unreadable run store was moved to analysis/{name} and a new store was started; the runs it held are not listed"
                )),
            )
        }
    };
    let run_id = record["run_id"].as_str().unwrap_or_default();
    if let Some(bytes) = snapshot {
        crate::durable::write_private(&snapshot_path(root, run_id), bytes)?;
    }
    document.runs.push(record.clone());
    let evicted = document.runs.len().saturating_sub(MAX_RUNS);
    let evicted = document.runs.drain(..evicted).collect::<Vec<_>>();
    document.evicted_runs += evicted.len() as u64;
    let written = serde_json::to_vec(&document)
        .map_err(Error::from)
        .and_then(|bytes| lease.write(&bytes));
    // A snapshot whose record is not in the store, or whose record was
    // evicted, is removed; one left behind by a crash is only unreferenced.
    let stale = match written {
        Ok(()) => evicted,
        Err(_) => vec![record.clone()],
    };
    for run in &stale {
        if let Some(id) = run["run_id"].as_str() {
            let _ = std::fs::remove_file(snapshot_path(root, id));
        }
    }
    written.map(|()| notice)
}

/// The contract check runs before a record is stored. Its error never carries
/// the validator's message, which quotes the offending value: a value derived
/// from captured code would reach a client that may not read content.
pub(super) fn checked(record: &Value) -> Result<()> {
    validation::schema("WasmRun", record, 500).map_err(|_| {
        Error::new(
            500,
            "The run record did not match its contract and was not stored; its values are not reported",
        )
    })
}

/// `length` bytes at `at` in a run's snapshot, as hex. A missing snapshot, or
/// one whose size differs from its record, is an integrity failure.
pub(super) fn snapshot_page(
    root: &Path,
    run_id: &str,
    size: Option<u64>,
    at: u64,
    length: u64,
) -> Result<String> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let missing = || {
        Error::new(
            500,
            "The memory snapshot of this WASM run is missing or damaged under analysis/wasm-run-memory",
        )
        .with_code(Code::ArtifactIntegrity)
    };
    let mut file = std::fs::File::open(snapshot_path(root, run_id)).map_err(|_| missing())?;
    if Some(file.metadata()?.len()) != size || at.saturating_add(length) > size.unwrap_or(0) {
        return Err(missing());
    }
    file.seek(SeekFrom::Start(at))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes).map_err(|_| missing())?;
    Ok(hex::encode(bytes))
}
