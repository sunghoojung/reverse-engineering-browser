//! What the session folder says about how each writer stopped: the broker's
//! and the receiver's stop records, the launcher's configuration, the clear
//! journal, and whether a writer still holds its lock. Read once per answer,
//! never followed through a symlink, and bounded, so a folder someone else
//! wrote cannot make the read large.
use crate::index_db::sidecar_path;
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
};

/// The broker's stop record beside the event store, the receiver's inside the
/// artifact store, and the launcher's configuration beside the event store.
pub const BROKER_STOP_SUFFIX: &str = ".broker-stop-v1.json";
pub const RECEIVER_STOP_FILE: &str = "receiver-stop-v1.json";
pub const CONFIGURATION_FILE: &str = "capture-configuration-v1.json";
/// One line per clear of the evidence, appended and synced before the clear.
pub const CLEAR_JOURNAL_SUFFIX: &str = ".cleared-v1.jsonl";
const LOCK_SUFFIX: &str = ".reb-lock-v1";
const RECEIVER_LOCK_FILE: &str = "evidence.reb-lock-v1";
const STOP_RECORD_BYTES: u64 = 16 * 1024;
const CONFIGURATION_BYTES: u64 = 256 * 1024;
const JOURNAL_BYTES: u64 = 1024 * 1024;
/// Entries of the blob directory looked at for streams a receiver left open.
const BLOB_ENTRIES: usize = 200_000;

/// One file as the verdict needs it.
#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    /// There is no such file.
    Absent,
    /// There is one and it cannot be used; the text says why.
    Unreadable(String),
    Present(Value),
}

/// What the clear journal holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clears {
    /// Lines that read as a clear.
    pub clears: u64,
    /// Bytes of the event store the clears removed, as the journal recorded them.
    pub event_bytes: u64,
    /// The journal exists but part of it does not read, so the count is a floor.
    pub damaged: bool,
}

/// The session folder's own account of how it was written.
#[derive(Debug)]
pub struct Files {
    pub broker_stop: Record,
    pub receiver_stop: Record,
    pub configuration: Record,
    /// None when there is no journal.
    pub clears: Option<Clears>,
    /// The event store's size now, when it exists.
    pub events_bytes: Option<u64>,
    /// Some(true) when the broker's lock is held, so a writer is active;
    /// None when the lock file cannot be probed.
    pub broker_active: Option<bool>,
    pub receiver_active: Option<bool>,
    /// Streams a receiver left half written in the blob directory.
    pub partial_streams: u64,
}

/// Reads at most `limit` bytes of a regular file without following a symlink.
fn read_regular(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("it cannot be opened ({})", error.kind())),
    };
    let metadata = file.metadata().map_err(|error| error.kind().to_string())?;
    if !metadata.is_file() {
        return Err("it is not a regular file".to_owned());
    }
    if metadata.len() > limit {
        return Err(format!("it is larger than {limit} bytes"));
    }
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("it cannot be read ({})", error.kind()))?;
    Ok(Some(bytes))
}

fn json_record(path: &Path, limit: u64) -> Record {
    match read_regular(path, limit) {
        Ok(None) => Record::Absent,
        Err(why) => Record::Unreadable(why),
        // A stop record is padded with spaces to a fixed size, which JSON
        // allows after its value.
        Ok(Some(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) if value.is_object() => Record::Present(value),
            Ok(_) => Record::Unreadable("it does not hold one JSON object".to_owned()),
            Err(_) => Record::Unreadable("it is not valid JSON".to_owned()),
        },
    }
}

fn clears(path: &Path) -> Option<Clears> {
    match read_regular(path, JOURNAL_BYTES) {
        Ok(None) => None,
        Err(_) => Some(Clears {
            damaged: true,
            ..Clears::default()
        }),
        Ok(Some(bytes)) => {
            let mut found = Clears::default();
            for line in bytes.split(|byte| *byte == b'\n') {
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                match serde_json::from_slice::<Value>(line) {
                    Ok(entry) if entry["schema"] == "reb-clear-journal-v1" => {
                        found.clears += 1;
                        found.event_bytes = found
                            .event_bytes
                            .saturating_add(entry["events_bytes"].as_u64().unwrap_or(0));
                    }
                    _ => found.damaged = true,
                }
            }
            // A journal with no readable line still says a clear began.
            found.clears = found.clears.max(u64::from(found.damaged));
            Some(found)
        }
    }
}

/// Whether another process holds the exclusive lock a writer keeps for its
/// whole life. A shared, non-blocking request is refused only while a writer
/// holds it, and is released at once.
#[cfg(unix)]
fn writer_active(lock: &Path) -> Option<bool> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    // SAFETY: the descriptor is open for the call and is not used afterwards.
    let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if taken == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        return Some(false);
    }
    (std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)).then_some(true)
}

#[cfg(not(unix))]
fn writer_active(_lock: &Path) -> Option<bool> {
    None
}

fn partial_streams(artifacts: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(artifacts.join("blobs")) else {
        return 0;
    };
    entries
        .take(BLOB_ENTRIES)
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("artifact-") && name.ends_with(".part")
        })
        .count() as u64
}

/// The folder of `store`, with the artifact store at `artifacts`.
pub fn read(store: &Path, artifacts: &Path) -> Files {
    let lock = |path: &Path, name: &str| writer_active(&path.join(name));
    let mut broker_lock = store.as_os_str().to_owned();
    broker_lock.push(LOCK_SUFFIX);
    let directory = store.parent().unwrap_or(Path::new("."));
    Files {
        broker_stop: json_record(
            &sidecar_path(store, BROKER_STOP_SUFFIX),
            STOP_RECORD_BYTES,
        ),
        receiver_stop: json_record(&artifacts.join(RECEIVER_STOP_FILE), STOP_RECORD_BYTES),
        configuration: json_record(&directory.join(CONFIGURATION_FILE), CONFIGURATION_BYTES),
        clears: clears(&sidecar_path(store, CLEAR_JOURNAL_SUFFIX)),
        events_bytes: std::fs::metadata(store)
            .ok()
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len()),
        broker_active: writer_active(Path::new(&broker_lock)),
        receiver_active: lock(artifacts, RECEIVER_LOCK_FILE),
        partial_streams: partial_streams(artifacts),
    }
}

/// The journal line for a clear of the event store, the origin trace store and
/// the request signal store, with the bytes each holds now.
pub fn clear_entry(stores: [&Path; 3]) -> Value {
    let size = |path: &Path| std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64);
    serde_json::json!({
        "schema": "reb-clear-journal-v1",
        "time_unix_ms": time,
        "events_bytes": size(stores[0]),
        "origin_trace_bytes": size(stores[1]),
        "request_signal_bytes": size(stores[2]),
    })
}

/// Appends one line to the clear journal and syncs it to the medium. The
/// clear calls this before it deletes anything: a journal that cannot be
/// written stops the clear, so no evidence is ever removed without a record.
pub fn journal_clear(store: &Path, entry: &Value) -> std::io::Result<()> {
    use std::io::Write;
    let path = sidecar_path(store, CLEAR_JOURNAL_SUFFIX);
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file: File = options.open(&path)?;
    let mut line = serde_json::to_vec(entry).map_err(std::io::Error::other)?;
    line.push(b'\n');
    file.write_all(&line)?;
    durable(&file)?;
    // The directory entry of a new journal must survive too.
    if let Some(parent) = path.parent() {
        durable(&File::open(parent)?)?;
    }
    Ok(())
}

/// Writes to the medium where the platform can ask the drive to empty its cache.
fn durable(file: &File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open for the call.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
    }
    file.sync_all()
}
