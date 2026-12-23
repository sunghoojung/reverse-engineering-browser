//! What the session folder says about how each writer stopped: the broker's
//! and the receiver's stop records, the launcher's configuration, the clear
//! journal, and whether a writer still holds its lock. Read once per answer,
//! never followed through a symlink, and bounded, so a folder someone else
//! wrote cannot make the read large.
use super::artifact_store::{self, Store};
use super::derived_stores::{self, Derived};
use super::recording::{self, RecordingFiles};
use super::recording_files::{self, Stored};
use crate::index_db::sidecar_path;
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
    time::Instant,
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
/// Entries of the artifact store looked at for streams a receiver left open.
/// The store folder holds the manifest, the lock, the stop record, the blob
/// directory and one `.part` file per open stream, so a few thousand is room.
const STORE_ENTRIES: usize = 10_000;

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
    /// Streams a receiver left half written in the artifact store folder.
    pub partial_streams: u64,
    /// The manifest and the blobs it names, as they are on disk.
    pub artifact_store: Store,
    /// The complete recording and the verifier's report of it, beside the store.
    pub recording: RecordingFiles,
    /// The files that recording is made of.
    pub recording_files: Stored,
    /// The trace and the signal store, which the broker derives from the events.
    pub derived: Derived,
}

/// The stores of one session.
#[derive(Clone, Copy, Debug)]
pub struct Stores<'a> {
    pub events: &'a Path,
    pub trace: &'a Path,
    pub signals: &'a Path,
    pub artifacts: &'a Path,
}

/// Reads at most `limit` bytes of a regular file without following a symlink.
pub(super) fn read_regular(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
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
pub(super) fn writer_active(lock: &Path) -> Option<bool> {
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
pub(super) fn writer_active(_lock: &Path) -> Option<bool> {
    None
}

/// A receiver writes an open stream to `artifact-<id>.part` in the store
/// folder itself (not the blob directory) until the stream ends, and removes
/// the file when it ends or aborts it, so one found now was left by a receiver
/// that did not finish. The name is the one `StreamFileName` makes.
fn is_stream_file(name: &str) -> bool {
    name.strip_prefix("artifact-")
        .and_then(|rest| rest.strip_suffix(".part"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

fn partial_streams(artifacts: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(artifacts) else {
        return 0;
    };
    entries
        .take(STORE_ENTRIES)
        .filter_map(Result::ok)
        .filter(|entry| is_stream_file(&entry.file_name().to_string_lossy()))
        .count() as u64
}

/// The launcher's configuration beside `store`.
pub fn configuration(store: &Path) -> Record {
    let directory = store.parent().unwrap_or(Path::new("."));
    json_record(&directory.join(CONFIGURATION_FILE), CONFIGURATION_BYTES)
}

/// Why a session with no Wasm samples may have none: it is a complete
/// recording that armed no sampler, so its streams hold every branch.
pub const SAMPLES_LEFT_TO_RECORDING: &str = "This session is a complete recording, which takes no Wasm dispatch samples unless asked. Its recording holds every branch: read it with list_recording_streams and get_recording_dispatchers, or start with wasm_every_record set to sample as well.";

/// Whether the session beside `store` left its Wasm samples to the recording.
pub fn samples_left_to_recording(store: &Path) -> bool {
    let Record::Present(configuration) = configuration(store) else {
        return false;
    };
    configuration["complete_recording"] == true
        && configuration["captures"]["wasm_dispatch"] == false
        && configuration["captures"]["wasm_call_indirect"] == false
}

/// The folder of the session's `stores`. The artifact manifest is read until
/// `deadline`, and the blobs it names and the recording's chunks are read back
/// as well when `verify` is set.
pub fn read(stores: &Stores<'_>, verify: bool, deadline: Instant) -> Files {
    let (store, artifacts) = (stores.events, stores.artifacts);
    let lock = |path: &Path, name: &str| writer_active(&path.join(name));
    let mut broker_lock = store.as_os_str().to_owned();
    broker_lock.push(LOCK_SUFFIX);
    let directory = store.parent().unwrap_or(Path::new("."));
    let broker_active = writer_active(Path::new(&broker_lock));
    let recording = recording::read(directory);
    Files {
        broker_stop: json_record(&sidecar_path(store, BROKER_STOP_SUFFIX), STOP_RECORD_BYTES),
        receiver_stop: json_record(&artifacts.join(RECEIVER_STOP_FILE), STOP_RECORD_BYTES),
        configuration: configuration(store),
        clears: clears(&sidecar_path(store, CLEAR_JOURNAL_SUFFIX)),
        events_bytes: std::fs::metadata(store)
            .ok()
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len()),
        broker_active,
        receiver_active: lock(artifacts, RECEIVER_LOCK_FILE),
        partial_streams: partial_streams(artifacts),
        artifact_store: artifact_store::read(artifacts, verify, deadline),
        recording_files: recording_files::read(
            directory,
            recording.recorder_active == Some(true),
            verify,
            deadline,
        ),
        recording,
        derived: derived_stores::read(
            stores.trace,
            stores.signals,
            broker_active == Some(true),
            deadline,
        ),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::AsRawFd;

    fn hold(path: &Path) -> File {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .unwrap();
        // SAFETY: the descriptor is open for the call.
        assert_eq!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        file
    }

    #[test]
    fn a_held_lock_says_a_writer_is_active_and_a_free_one_says_it_is_not() {
        let directory = tempfile::tempdir().unwrap();
        let lock = directory.path().join("events.jsonl.reb-lock-v1");
        // No lock file: nobody can be asked, which is not "nobody holds it".
        assert_eq!(writer_active(&lock), None);
        let writer = hold(&lock);
        assert_eq!(writer_active(&lock), Some(true));
        drop(writer);
        assert_eq!(writer_active(&lock), Some(false));
        // Probing releases at once: a writer can take the lock right after.
        drop(hold(&lock));
        // A directory is not a lock file.
        assert_eq!(writer_active(directory.path()), None);
    }

    #[test]
    fn a_folder_reads_each_writers_lock_by_its_own_name() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("events.jsonl");
        let artifacts = directory.path().join("artifacts");
        std::fs::create_dir(&artifacts).unwrap();
        std::fs::write(&store, b"").unwrap();
        let stores = Stores {
            events: &store,
            trace: &directory.path().join("origin-trace.jsonl"),
            signals: &directory.path().join("request-signals.jsonl"),
            artifacts: &artifacts,
        };
        let broker = hold(&directory.path().join("events.jsonl.reb-lock-v1"));
        let files = read(
            &stores,
            false,
            Instant::now() + std::time::Duration::from_secs(5),
        );
        assert_eq!(files.broker_active, Some(true));
        assert_eq!(files.receiver_active, None);
        let receiver = hold(&artifacts.join("evidence.reb-lock-v1"));
        let files = read(
            &stores,
            false,
            Instant::now() + std::time::Duration::from_secs(5),
        );
        assert_eq!(
            (files.broker_active, files.receiver_active),
            (Some(true), Some(true))
        );
        drop((broker, receiver));
        let files = read(
            &stores,
            false,
            Instant::now() + std::time::Duration::from_secs(5),
        );
        assert_eq!(
            (files.broker_active, files.receiver_active),
            (Some(false), Some(false))
        );
    }

    #[test]
    fn only_half_written_streams_count_as_streams_left_open() {
        let directory = tempfile::tempdir().unwrap();
        let artifacts = directory.path();
        // An empty store: nothing left open.
        assert_eq!(partial_streams(artifacts), 0);
        // The receiver puts an open stream in the store folder, never in the
        // blob directory, so a file there is not one.
        let blobs = artifacts.join("blobs");
        std::fs::create_dir(&blobs).unwrap();
        std::fs::write(blobs.join("artifact-8.part"), b"x").unwrap();
        assert_eq!(partial_streams(artifacts), 0);
        for name in [
            "artifact-1.part",
            "artifact-22.part",
            "artifact-3.bin",
            "artifact-.part",
            "artifact-x7.part",
            "other.part",
            "artifact-4.part.tmp",
        ] {
            std::fs::write(artifacts.join(name), b"x").unwrap();
        }
        assert_eq!(partial_streams(artifacts), 2);
    }

    #[test]
    fn a_torn_journal_line_is_damage_and_a_clear_that_began_is_still_a_clear() {
        let directory = tempfile::tempdir().unwrap();
        let journal = directory.path().join("journal");
        assert_eq!(clears(&journal), None);
        let entry = serde_json::to_string(&clear_entry([&journal, &journal, &journal])).unwrap();
        let mut file = File::create(&journal).unwrap();
        writeln!(file, "{entry}").unwrap();
        assert_eq!(
            clears(&journal),
            Some(Clears {
                clears: 1,
                event_bytes: 0,
                damaged: false
            })
        );
        // A line cut off by a crash: the readable clear is kept, the damage is named.
        write!(file, "{{\"schema\":\"reb-clear-jour").unwrap();
        let found = clears(&journal).unwrap();
        assert!(found.damaged && found.clears == 1, "{found:?}");
        // Nothing readable: a journal still says a clear began.
        std::fs::write(&journal, b"{\"schema\":\"reb-clear-jour").unwrap();
        let found = clears(&journal).unwrap();
        assert!(found.damaged && found.clears == 1, "{found:?}");
        // Another schema is damage too, never a clear it was not.
        std::fs::write(&journal, b"{\"schema\":\"other\"}\n").unwrap();
        assert!(clears(&journal).unwrap().damaged);
    }

    #[test]
    fn a_stop_record_is_never_read_through_a_link_or_past_its_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stop.json");
        assert_eq!(json_record(&path, 4096), Record::Absent);
        std::fs::write(&path, b"{\"schema\":\"x\"}   \n").unwrap();
        assert!(matches!(json_record(&path, 4096), Record::Present(_)));
        std::fs::write(&path, vec![b' '; 5000]).unwrap();
        assert!(matches!(json_record(&path, 4096), Record::Unreadable(_)));
        std::fs::write(&path, b"[1]").unwrap();
        assert!(matches!(json_record(&path, 4096), Record::Unreadable(_)));
        let link = directory.path().join("link.json");
        std::fs::write(&path, b"{}").unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(matches!(json_record(&link, 4096), Record::Unreadable(_)));
    }
}
