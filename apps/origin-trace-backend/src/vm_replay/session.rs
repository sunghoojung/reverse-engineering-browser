//! What a session has for a job: a recording that is over, and the lock that keeps
//! two backends from replaying it at once.
use crate::{
    error::{Code, Error, Result},
    recording_clear::LOCK_NAME,
    recording_stream::{
        replays,
        service::Service,
        source::WordSource,
        words::{Word, classify, kind},
    },
    session_completeness::{files::writer_active, recording::FOLDER},
};
use std::{
    fs::{DirBuilder, File, OpenOptions, TryLockError},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

/// Held by the backend whose job runs, in the folder of the session's replays.
const LOCK: &str = "states-job.lock";
/// A process that this backend starts holds its files for a moment.
const LOCK_WAIT: Duration = Duration::from_millis(500);
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Whether there is a recording that a replay can be made of: `ready`, `none`, or
/// `unfinished` while the session still writes it. A recorder that was killed closed
/// nothing, and what it wrote is all there will be.
pub fn recorded(session: &Path, recordings: &Service) -> Result<&'static str> {
    let found = recordings
        .recording(session)
        .map_err(|error| Error::new(500, error.to_string()))?;
    let Some(recording) = found else {
        return Ok("none");
    };
    let closed = recording.manifest.is_some_and(|manifest| manifest.closed);
    let writes = || writer_active(&session.join(FOLDER).join(LOCK_NAME)) == Some(true);
    Ok(if !closed && writes() {
        "unfinished"
    } else {
        "ready"
    })
}

/// The digest of the V8 sources that the browser wrote into the recording
/// (`protocol/native-recording-stream-v1.md`), which only a program of the same sources
/// has. 0 for a browser that names none, and `None` without a stream that began.
pub fn sources(session: &Path, recordings: &Service) -> Option<u32> {
    let recording = recordings.recording(session).ok()??;
    recording.folders.iter().find_map(|stream| {
        let mut begin = [0; 4];
        let read = recording.files(*stream).ok()?.read(0, &mut begin).ok()?;
        let Word::Header(header) = classify(begin[0]) else {
            return None;
        };
        (read == begin.len() && header.kind == kind::STREAM_BEGIN).then(|| (begin[3] >> 32) as u32)
    })
}

/// The lock of the session's jobs, or `None` when another backend has it.
pub fn lock(session: &Path) -> Result<Option<File>> {
    let folder = session.join(replays::FOLDER);
    let open = || {
        match DirBuilder::new().mode(0o700).create(&folder) {
            Err(why) if why.kind() != std::io::ErrorKind::AlreadyExists => return Err(why),
            _ => {}
        }
        // Not through a link, which would lead out of the session.
        if !std::fs::symlink_metadata(&folder)?.is_dir() {
            return Err(std::io::Error::other(format!(
                "{} is no folder",
                folder.display()
            )));
        }
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(folder.join(LOCK))
    };
    let failed =
        |why: std::io::Error| Error::new(500, format!("The replays of this session: {why}"));
    let file = open().map_err(failed)?;
    let until = Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(LOOK_EVERY);
            }
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(why)) => return Err(failed(why)),
        }
    }
}

/// Refuses a session that has nothing to replay yet.
pub fn has_ended(session: &Path, recordings: &Service) -> Result<()> {
    let conflict = |why: &str| Err(Error::conflict(why).with_code(Code::StateConflict));
    match recorded(session, recordings)? {
        "none" => {
            conflict("This session has no recording. Start a session with a light recording first")
        }
        "unfinished" => conflict(
            "The session is still being recorded. End it first; a replay needs the whole recording",
        ),
        _ => Ok(()),
    }
}
