//! What a chunk file is known to hold, and since when.
//!
//! A chunk is 16 MiB and a recording has thousands, so its digest is taken
//! once and remembered in the index of its stream. A remembered digest says
//! something about one state of one file: a [`Stamp`] goes with it, and a file
//! with another stamp is hashed again. The index beside it was read from those
//! same files, so what is remembered also says whether the index still
//! describes them.
use super::{
    error::Result,
    index::Index,
    source::{CHUNK_HEADER_BYTES, ChunkMeta},
};
use crate::file_stamp::Stamp;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// What is known of a chunk's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Words {
    /// The index was read from this file; its digest was not taken.
    Read,
    /// They hash to the digest the manifest lists.
    Match,
    /// They do not.
    Differ,
}

/// What is remembered of a chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub words: Words,
    /// None for an entry of an older reader, which kept no stamp.
    pub stamp: Option<Stamp>,
    /// The digest compared with, empty when none was.
    pub digest: String,
    /// How many words were hashed.
    pub count: u64,
}

impl Known {
    fn text(&self) -> String {
        let stamp = self.stamp.unwrap_or_default();
        format!(
            "{}:{}:{}:{}:{}:{}:{}",
            match self.words {
                Words::Read => "read",
                Words::Match => "match",
                Words::Differ => "differ",
            },
            stamp.bytes,
            stamp.inode,
            stamp.modified,
            stamp.changed,
            self.count,
            self.digest
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split(':').collect();
        let words = match (parts.first().copied()?, parts.len()) {
            ("read", 7) => Words::Read,
            ("match", 7) => Words::Match,
            ("differ", 7) => Words::Differ,
            // `digest:words:bytes`: an older reader kept matches only.
            (digest, 3) => {
                return Some(Self {
                    words: Words::Match,
                    stamp: None,
                    digest: digest.to_owned(),
                    count: parts[1].parse().ok()?,
                });
            }
            _ => return None,
        };
        Some(Self {
            words,
            stamp: Some(Stamp {
                bytes: parts[1].parse().ok()?,
                inode: parts[2].parse().ok()?,
                modified: parts[3].parse().ok()?,
                changed: parts[4].parse().ok()?,
            }),
            count: parts[5].parse().ok()?,
            digest: parts[6].to_owned(),
        })
    }

    /// Whether this is about the file as it is now.
    pub fn is_of(&self, chunk: &ChunkMeta) -> bool {
        self.stamp == Some(chunk.stamp)
    }

    /// Whether the file can be a copy of the one this is about, made with its
    /// times: only the inode and the change time differ then.
    pub fn is_copied_to(&self, chunk: &ChunkMeta) -> bool {
        self.stamp.is_some_and(|held| {
            held.inode != chunk.stamp.inode
                && held.bytes == chunk.stamp.bytes
                && held.modified == chunk.stamp.modified
        })
    }

    /// Whether the words of `chunk` hash to `expected`, when this says so.
    pub fn matches(&self, chunk: &ChunkMeta, expected: &str) -> Option<bool> {
        let settled = self.words != Words::Read
            && self.is_of(chunk)
            && self.count == chunk.words
            && self.digest.eq_ignore_ascii_case(expected);
        settled.then_some(self.words == Words::Match)
    }
}

/// What is known of the chunks of one stream when it is judged.
#[derive(Default)]
pub struct Digests {
    pub known: HashMap<u64, Known>,
    /// Chunks that could not be read, and why.
    pub unread: HashMap<u64, String>,
}

impl Digests {
    /// Whether the words of `chunk` hash to `expected`: `None` when nobody
    /// looked since the file was last changed.
    pub fn matches(
        &self,
        chunk: &ChunkMeta,
        expected: &str,
    ) -> std::result::Result<Option<bool>, &str> {
        match self.unread.get(&chunk.number) {
            Some(why) => Err(why),
            None => Ok(self
                .known
                .get(&chunk.number)
                .and_then(|known| known.matches(chunk, expected))),
        }
    }
}

const KEY: &str = "digest:";

/// Everything remembered in an index, by chunk number.
pub fn known(index: &Index) -> Result<HashMap<u64, Known>> {
    Ok(index
        .meta_with_prefix(KEY)?
        .into_iter()
        .filter_map(|(key, value)| {
            Some((key.strip_prefix(KEY)?.parse().ok()?, Known::parse(&value)?))
        })
        .collect())
}

pub fn remember(index: &Index, chunk: u64, known: &Known) -> Result<()> {
    index.set_meta_text(&format!("{KEY}{chunk}"), &known.text())
}

/// The digest of the first `count` words of a chunk file and the stamp of the
/// file they were read from.
pub fn hash(path: &Path, count: u64) -> std::io::Result<(String, Stamp)> {
    let mut file = File::open(path)?;
    let stamp = Stamp::of(&file.metadata()?);
    file.seek(SeekFrom::Start(CHUNK_HEADER_BYTES))?;
    let mut hasher = Sha256::new();
    let mut remaining = count.saturating_mul(8);
    let mut buffer = vec![0u8; 1 << 20];
    while remaining > 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n])?;
        hasher.update(&buffer[..n]);
        remaining -= n as u64;
    }
    Ok((hex::encode(hasher.finalize()), stamp))
}
