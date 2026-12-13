//! Verified artifact content reads: many blobs through one opened `blobs`
//! directory, byte ranges, and a stream hashed as it is read.
use super::regular_file;
use crate::error::{Code, Error, Result, check_cancelled};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::fs::OpenOptions;
use std::{fs::File, io::Read, path::Path, sync::atomic::AtomicBool};

/// Verified reads of many artifacts' content for one pass, with the store's
/// `blobs` directory resolved and opened once. A validated record's content
/// path is `blobs/<sha256>.bin`, so the directory is the only component that
/// could lead outside the store: it must be a real directory inside the
/// canonical root, and each blob is opened beneath it without following a
/// link, which refuses a link `content` would follow to a file inside the
/// store. Size and SHA-256 are checked on every read; integrity is never
/// cached.
pub struct Blobs {
    #[cfg(unix)]
    directory: File,
    #[cfg(not(unix))]
    root: std::path::PathBuf,
}

impl Blobs {
    /// The store's blobs directory, or None when the store has none.
    pub fn open(root: &Path) -> Result<Option<Self>> {
        let root = match root.canonicalize() {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let path = root.join("blobs");
            let opened = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&path);
            match opened {
                Ok(directory) => Ok(Some(Self { directory })),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(Error::new(
                    500,
                    "Artifact content path escapes the artifact store",
                )),
            }
        }
        #[cfg(not(unix))]
        Ok(Some(Self { root }))
    }

    /// The content of the blob with this SHA-256 into `bytes`, when it is a
    /// regular file of `byte_size` bytes, at most `maximum`, whose digest
    /// matches.
    pub fn read(
        &self,
        sha256: &[u8; 32],
        byte_size: u64,
        maximum: usize,
        bytes: &mut Vec<u8>,
    ) -> Result<()> {
        let name = format!("{}.bin", hex::encode(sha256));
        #[cfg(unix)]
        let file = {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = std::ffi::CString::new(name)
                .map_err(|_| Error::new(500, "Malformed artifact content path"))?;
            // SAFETY: `directory` is an open directory descriptor this value
            // owns for the call, `name` is a NUL-terminated string that lives
            // across it, and a returned descriptor is owned by the File at once.
            let fd = unsafe {
                libc::openat(
                    self.directory.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            // SAFETY: `fd` was just opened and nothing else owns it.
            unsafe { File::from_raw_fd(fd) }
        };
        #[cfg(not(unix))]
        let file = regular_file(&self.root.join("blobs").join(name))?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(Error::new(
                500,
                "Artifact content path escapes the artifact store",
            ));
        }
        if metadata.len() != byte_size {
            return Err(Error::new(500, "Artifact content byte size is invalid")
                .with_code(Code::ArtifactIntegrity));
        }
        if byte_size > maximum as u64 {
            return Err(Error::bad("Artifact content exceeds its byte limit"));
        }
        bytes.clear();
        file.take(maximum as u64 + 1).read_to_end(bytes)?;
        if bytes.len() as u64 != byte_size {
            return Err(Error::new(500, "Artifact content byte size is invalid")
                .with_code(Code::ArtifactIntegrity));
        }
        if Sha256::digest(&bytes[..]).as_slice() != sha256 {
            return Err(Error::new(500, "Artifact content hash is invalid")
                .with_code(Code::ArtifactIntegrity));
        }
        Ok(())
    }

    /// `work` applied to each item's verified content, or to its read error,
    /// on a few threads that each reuse one buffer. Results keep the items'
    /// order. Items whose `wanted` is None are skipped. Stops early, leaving
    /// the rest None, once `cancel` is set.
    pub fn read_all<T: Sync, R: Send>(
        &self,
        items: &[T],
        wanted: impl Fn(&T) -> Option<([u8; 32], u64, usize)> + Sync,
        work: impl Fn(&T, Result<&[u8]>) -> R + Sync,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Vec<Option<R>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        // Reads are small and mostly cached: a few threads hide the open and
        // read latency without crowding the backend's other blocking readers.
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 8)
            .min(items.len().max(1));
        let next = AtomicUsize::new(0);
        let mut results: Vec<Option<R>> = Vec::with_capacity(items.len());
        results.resize_with(items.len(), || None);
        let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    scope.spawn(|| {
                        let (mut done, mut bytes) = (Vec::new(), Vec::new());
                        loop {
                            let at = next.fetch_add(1, Ordering::Relaxed);
                            if at >= items.len() || cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let Some((sha256, byte_size, maximum)) = wanted(&items[at]) else {
                                continue;
                            };
                            let read = self.read(&sha256, byte_size, maximum, &mut bytes);
                            done.push((at, work(&items[at], read.map(|()| &bytes[..]))));
                        }
                        done
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        });
        for (at, result) in parts.into_iter().flatten() {
            results[at] = Some(result);
        }
        results
    }
}

pub fn verified_range(
    root: &Path,
    artifact: &Value,
    offset: usize,
    limit: usize,
) -> Result<Vec<u8>> {
    verified_range_cancellable(root, artifact, offset, limit, &AtomicBool::new(false))
}

/// `verified_range` for a request that can go away. The whole file is hashed
/// for every range, so a large artifact takes as long as its disk needs; the
/// read stops between 64 KiB blocks once `cancelled` is set.
pub fn verified_range_cancellable(
    root: &Path,
    artifact: &Value,
    offset: usize,
    limit: usize,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>> {
    let mut reader = VerifiedReader::open(root, artifact)?;
    let wanted = usize::try_from(reader.expected)
        .unwrap_or(usize::MAX)
        .saturating_sub(offset);
    let mut selected = Vec::with_capacity(limit.min(wanted));
    let mut buffer = [0u8; 64 * 1024];
    let mut position = 0usize;
    loop {
        check_cancelled(cancelled, "Artifact content")?;
        let size = reader.read(&mut buffer).map_err(|error| {
            if error.kind() == std::io::ErrorKind::InvalidData {
                Error::new(500, error.to_string()).with_code(Code::ArtifactIntegrity)
            } else {
                error.into()
            }
        })?;
        if size == 0 {
            break;
        }
        let start = offset.saturating_sub(position).min(size);
        let end = offset
            .saturating_add(limit)
            .saturating_sub(position)
            .min(size);
        if end > start {
            selected.extend_from_slice(&buffer[start..end]);
        }
        position += size;
    }
    Ok(selected)
}

/// An artifact's bytes as a stream, hashed as they are read. The end of the
/// stream is an `InvalidData` error unless exactly the recorded size and
/// SHA-256 were read, so a caller that reads to the end has seen the
/// recorded bytes and nothing else, whatever their size.
pub struct VerifiedReader {
    file: File,
    hash: Sha256,
    position: u64,
    expected: u64,
    sha256: String,
    verified: bool,
}
impl VerifiedReader {
    pub fn open(root: &Path, artifact: &Value) -> Result<Self> {
        let root = root.canonicalize()?;
        let path = root
            .join(
                artifact["content_path"]
                    .as_str()
                    .ok_or_else(|| Error::new(500, "Malformed artifact content path"))?,
            )
            .canonicalize()?;
        if !path.starts_with(&root) {
            return Err(Error::new(
                500,
                "Artifact content path escapes the artifact store",
            ));
        }
        let file = regular_file(&path)?;
        let expected = artifact["byte_size"]
            .as_u64()
            .ok_or_else(|| Error::new(500, "Artifact content byte size is invalid"))?;
        if file.metadata()?.len() != expected {
            return Err(Error::new(500, "Artifact content byte size is invalid")
                .with_code(Code::ArtifactIntegrity));
        }
        Ok(Self {
            file,
            hash: Sha256::new(),
            position: 0,
            expected,
            sha256: artifact["sha256"].as_str().unwrap_or("").to_owned(),
            verified: false,
        })
    }
}
impl Read for VerifiedReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let invalid = |message| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
        let size = self.file.read(buffer)?;
        if size == 0 {
            if !self.verified {
                if self.position != self.expected
                    || self.file.metadata()?.len() != self.expected
                    || hex::encode(self.hash.finalize_reset()) != self.sha256
                {
                    return Err(invalid("Artifact content integrity is invalid"));
                }
                self.verified = true;
            }
            return Ok(0);
        }
        self.position += size as u64;
        if self.position > self.expected {
            return Err(invalid("Artifact changed during verification"));
        }
        self.hash.update(&buffer[..size]);
        Ok(size)
    }
}
