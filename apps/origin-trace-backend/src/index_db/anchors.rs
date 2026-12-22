//! Digests of the bytes at both ends of an indexed prefix, which tell whether
//! a store still holds what the index read from it.
use crate::error::Result;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

/// Bytes hashed at each end of the indexed prefix to recognize the same file.
const ANCHOR_BYTES: u64 = 4096;

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The first and last `ANCHOR_BYTES` before `end`, or None when the file now
/// ends before `end`, as one truncated since it was measured does.
pub(super) fn ends(file: &mut File, end: u64) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut read = |start: u64, end: u64| -> Result<Option<Vec<u8>>> {
        let mut bytes = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        match file.read_exact(&mut bytes) {
            Ok(()) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(error.into()),
        }
    };
    let head = read(0, end.min(ANCHOR_BYTES))?;
    let tail = read(end.saturating_sub(ANCHOR_BYTES), end)?;
    Ok(head.zip(tail))
}

/// The anchors of a prefix: digests of its `ends`.
pub(super) fn anchors((head, tail): &(Vec<u8>, Vec<u8>)) -> (String, String) {
    (digest(head), digest(tail))
}

/// The bytes one fold read that the anchors of its end cover: those before
/// `ANCHOR_BYTES` and the last `ANCHOR_BYTES`.
#[derive(Default)]
pub(super) struct Folded {
    head: Vec<u8>,
    tail: Vec<u8>,
}
impl Folded {
    /// Keeps what `bytes`, read at offset `start`, adds to either end.
    pub(super) fn add(&mut self, start: u64, bytes: &[u8]) {
        if start < ANCHOR_BYTES {
            let take = ((ANCHOR_BYTES - start) as usize).min(bytes.len());
            self.head.extend_from_slice(&bytes[..take]);
        }
        let keep = ANCHOR_BYTES as usize;
        if bytes.len() >= keep {
            self.tail.clear();
            self.tail.extend_from_slice(&bytes[bytes.len() - keep..]);
        } else {
            self.keep(bytes);
        }
    }

    /// Keeps what `next`, the bytes read right after these, adds to either end.
    pub(super) fn append(&mut self, next: &Self) {
        self.head.extend_from_slice(&next.head);
        self.keep(&next.tail);
    }

    /// Whether `file` still has the last bytes read, up to `at`.
    pub(super) fn ends_at(&self, file: &mut File, at: u64) -> Result<bool> {
        Ok(ends(file, at)?.is_some_and(|(_, tail)| tail.ends_with(&self.tail)))
    }

    fn keep(&mut self, bytes: &[u8]) {
        self.tail.extend_from_slice(bytes);
        let excess = self.tail.len().saturating_sub(ANCHOR_BYTES as usize);
        self.tail.drain(..excess);
    }

    /// The anchors of `at` for an index that held `from` bytes under `stored`
    /// and then read these up to `at`. They describe what the index holds,
    /// never a later read of the file, and only while the file still holds
    /// it: None when the prefix or the bytes read changed since, as a store
    /// rewritten in place during the fold does.
    pub(super) fn anchors(
        &self,
        file: &mut File,
        stored: &(String, String),
        from: u64,
        at: u64,
    ) -> Result<Option<(String, String)>> {
        let Some((head, tail)) = ends(file, from)? else {
            return Ok(None);
        };
        if from > 0 && (digest(&head), digest(&tail)) != *stored {
            return Ok(None);
        }
        // Fewer bytes read than an anchor spans: the tail reaches before `from`.
        let before = at.min(ANCHOR_BYTES) as usize - self.tail.len();
        let held = (
            [head.as_slice(), &self.head].concat(),
            [&tail[tail.len() - before..], &self.tail].concat(),
        );
        Ok((ends(file, at)? == Some(held.clone())).then(|| anchors(&held)))
    }
}
