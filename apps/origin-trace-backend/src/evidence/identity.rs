//! Identities of store files for caches and etags: metadata, and a content
//! digest remembered while the file has settled.
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Read, path::Path};

pub fn resource_etag(path: &Path, signature: &str) -> String {
    let metadata = path.metadata().ok();
    let size = metadata.as_ref().map_or(0, |m| m.len());
    let modified = metadata
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!(
        "\"{}\"",
        hex::encode(Sha256::digest(format!(
            "{}:{size}:{modified}:{signature}",
            path.display()
        )))
    )
}

// Change time is not a reliable content clock: some filesystems leave it
// unchanged for a same-size rewrite, and restoring mtime can make that rewrite
// invisible to a metadata-only etag. The digest covers the bytes. Callers that
// must not follow links pass `follow` false and keep the link identity instead
// of the target's bytes.
pub(crate) fn observed_identity(path: &Path, follow: bool, read: &mut dyn FnMut(u64)) -> String {
    identity(path, follow, u64::MAX, read).expect("no file is over the most")
}

/// `observed_identity` when that takes reading at most `most` bytes, so that a
/// caller that may not wait learns that a long store has to be read first.
pub(crate) fn observed_identity_within(path: &Path, follow: bool, most: u64) -> Option<String> {
    identity(path, follow, most, &mut |_| ())
}

/// The part of `observed_identity` that takes no read: two that differ are of
/// a changed file, and two that agree leave only its bytes to compare.
pub(crate) fn observed_metadata(path: &Path) -> String {
    match path.symlink_metadata() {
        Ok(metadata) => metadata_identity(&metadata),
        Err(error) => format!("missing:{:?}", error.kind()),
    }
}

/// `read` is told of the file's bytes as they are accounted for.
fn identity(path: &Path, follow: bool, most: u64, read: &mut dyn FnMut(u64)) -> Option<String> {
    let metadata = if follow {
        path.metadata()
    } else {
        path.symlink_metadata()
    };
    let stat = match &metadata {
        Ok(metadata) => metadata_identity(metadata),
        Err(error) => format!("missing:{:?}", error.kind()),
    };
    let digest = match &metadata {
        Ok(metadata) if !follow && metadata.file_type().is_symlink() => "symlink".to_owned(),
        Ok(metadata) => remembered_digest(path, follow, &stat, metadata, most, read)?,
        Err(error) => format!("unreadable:{:?}", error.kind()),
    };
    Some(format!("{stat}:{digest}"))
}

/// Longer than the change-time granularity of any filesystem the store can
/// live on (one second on HFS+ and ext3, nanoseconds on APFS and ext4).
pub(super) const SETTLED: std::time::Duration = std::time::Duration::from_secs(3);

struct Remembered {
    stat: String,
    size: u64,
    modified: Option<std::time::SystemTime>,
    // When the read that produced `digest` began.
    read_at: std::time::SystemTime,
    digest: String,
}

/// A store's content digest, read again only when it may have changed. A
/// long session's store is hundreds of megabytes, and every poll and analysis
/// read asks for it. A digest is reused only while the file keeps its
/// identity, size, modification and change times, and only when its read
/// began `SETTLED` after that change time, as git treats a racily clean index
/// entry: any later write then lands in a later change-time tick and shows.
fn remembered_digest(
    path: &Path,
    follow: bool,
    stat: &str,
    metadata: &std::fs::Metadata,
    most: u64,
    read: &mut dyn FnMut(u64),
) -> Option<String> {
    static REMEMBERED: std::sync::Mutex<Vec<((std::path::PathBuf, bool), Remembered)>> =
        std::sync::Mutex::new(Vec::new());
    let (size, modified, changed) = (
        metadata.len(),
        metadata.modified().ok(),
        change_time(metadata),
    );
    let key = (path.to_path_buf(), follow);
    {
        let remembered = REMEMBERED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, entry)) = remembered.iter().find(|(candidate, _)| *candidate == key)
            && entry.stat == stat
            && entry.size == size
            && entry.modified == modified
            && changed.is_some_and(|changed| changed + SETTLED <= entry.read_at)
        {
            read(size);
            return Some(entry.digest.clone());
        }
    }
    if size > most {
        return None;
    }
    let read_at = std::time::SystemTime::now();
    let digest = content_digest(path, read);
    if digest.starts_with("unreadable:") {
        return Some(digest);
    }
    let mut remembered = REMEMBERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    remembered.retain(|(candidate, _)| *candidate != key);
    // A backend reads a handful of stores; the oldest entry goes first.
    if remembered.len() >= 64 {
        remembered.remove(0);
    }
    remembered.push((
        key,
        Remembered {
            stat: stat.to_owned(),
            size,
            modified,
            read_at,
            digest: digest.clone(),
        },
    ));
    Some(digest)
}

fn change_time(metadata: &std::fs::Metadata) -> Option<std::time::SystemTime> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let seconds = u64::try_from(metadata.ctime()).ok()?;
        let nanos = u32::try_from(metadata.ctime_nsec()).ok()?;
        std::time::UNIX_EPOCH.checked_add(std::time::Duration::new(seconds, nanos))
    }
    #[cfg(not(unix))]
    {
        // No change time: the latest of creation and modification stands in.
        metadata.created().ok().max(metadata.modified().ok())
    }
}

fn metadata_identity(metadata: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}",
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", metadata.created())
    }
}

#[cfg(test)]
pub(super) static DIGEST_READS: std::sync::Mutex<Vec<std::path::PathBuf>> =
    std::sync::Mutex::new(Vec::new());

fn content_digest(path: &Path, read: &mut dyn FnMut(u64)) -> String {
    #[cfg(test)]
    DIGEST_READS.lock().unwrap().push(path.to_path_buf());
    // O_NONBLOCK so a FIFO substituted for the store cannot stall the cache key.
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) => return format!("unreadable:{:?}", error.kind()),
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return "unreadable:not-a-file".to_owned();
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                hasher.update(&buffer[..count]);
                read(count as u64);
            }
            Err(error) => return format!("unreadable:{:?}", error.kind()),
        }
    }
    hex::encode(hasher.finalize())
}
