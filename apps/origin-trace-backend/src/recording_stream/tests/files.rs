//! A recording folder written to disk for the reader's tests: chunk files in
//! the format of the contract and a manifest, made by code that shares
//! nothing with the reader.
use crate::recording_stream::source::{CHUNK_HEADER_BYTES, CHUNK_WORDS};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct StreamSpec {
    pub stream: u64,
    pub words: Vec<u64>,
    pub state: &'static str,
    pub process_id: u64,
    /// The last chunk is still written: its header names no word count.
    pub open_chunk: bool,
}

impl StreamSpec {
    pub fn new(stream: u64, words: Vec<u64>, state: &'static str) -> Self {
        Self {
            stream,
            words,
            state,
            process_id: 500 + stream,
            open_chunk: false,
        }
    }
}

pub struct Disk {
    pub dir: tempfile::TempDir,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Disk {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn session(&self) -> &Path {
        self.dir.path()
    }

    pub fn chunk_path(&self, stream: u64, chunk: u64) -> PathBuf {
        self.session()
            .join("recording/streams")
            .join(stream.to_string())
            .join(format!("{chunk}.rebr"))
    }

    /// Writes the chunk files of one stream and returns the manifest entry.
    pub fn write_stream(&self, spec: &StreamSpec) -> serde_json::Value {
        let dir = self
            .session()
            .join("recording/streams")
            .join(spec.stream.to_string());
        fs::create_dir_all(&dir).unwrap();
        let mut chunks = Vec::new();
        for (n, part) in spec.words.chunks(CHUNK_WORDS as usize).enumerate() {
            let mut bytes = Vec::with_capacity(CHUNK_HEADER_BYTES as usize + part.len() * 8);
            bytes.extend_from_slice(b"REBCHNK1");
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&spec.stream.to_le_bytes());
            bytes.extend_from_slice(&(n as u64).to_le_bytes());
            bytes.extend_from_slice(&((n as u64) * CHUNK_WORDS).to_le_bytes());
            let open = spec.open_chunk && (n + 1) * CHUNK_WORDS as usize >= spec.words.len();
            bytes.extend_from_slice(&(if open { 0 } else { part.len() as u64 }).to_le_bytes());
            bytes.resize(CHUNK_HEADER_BYTES as usize, 0);
            let body_from = bytes.len();
            for word in part {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            let digest = hex(&Sha256::digest(&bytes[body_from..]));
            fs::write(dir.join(format!("{n}.rebr")), &bytes).unwrap();
            // The recorder writes no digest for the chunk it still holds open.
            let digest = if open {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(digest)
            };
            chunks.push(serde_json::json!({"words": part.len(), "sha256": digest}));
        }
        serde_json::json!({
            "stream": spec.stream, "process_id": spec.process_id, "thread_id": 7,
            "thread_kind": 1, "state": spec.state, "words": spec.words.len(),
            "discarded_words": 0, "chunks": chunks,
        })
    }

    /// Writes a stream of `total` words made by `word_at`, one chunk at a time,
    /// so a stream of any size is written with one chunk in memory. Returns
    /// the manifest entry.
    pub fn write_generated(
        &self,
        stream: u64,
        total: u64,
        state: &str,
        word_at: impl Fn(u64) -> u64,
    ) -> serde_json::Value {
        let dir = self
            .session()
            .join("recording/streams")
            .join(stream.to_string());
        fs::create_dir_all(&dir).unwrap();
        let mut chunks = Vec::new();
        let mut first = 0u64;
        let mut n = 0u64;
        while first < total {
            let len = CHUNK_WORDS.min(total - first);
            let mut bytes = Vec::with_capacity(CHUNK_HEADER_BYTES as usize + len as usize * 8);
            bytes.extend_from_slice(b"REBCHNK1");
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&stream.to_le_bytes());
            bytes.extend_from_slice(&n.to_le_bytes());
            bytes.extend_from_slice(&first.to_le_bytes());
            bytes.extend_from_slice(&len.to_le_bytes());
            bytes.resize(CHUNK_HEADER_BYTES as usize, 0);
            let body_from = bytes.len();
            for i in first..first + len {
                bytes.extend_from_slice(&word_at(i).to_le_bytes());
            }
            let digest = hex(&Sha256::digest(&bytes[body_from..]));
            fs::write(dir.join(format!("{n}.rebr")), &bytes).unwrap();
            chunks.push(serde_json::json!({"words": len, "sha256": digest}));
            first += len;
            n += 1;
        }
        serde_json::json!({
            "stream": stream, "process_id": 500 + stream, "thread_id": 7,
            "thread_kind": 1, "state": state, "words": total,
            "discarded_words": 0, "chunks": chunks,
        })
    }

    /// Writes every stream and the manifest.
    pub fn write(&self, specs: &[StreamSpec], closed: bool) {
        let streams: Vec<_> = specs.iter().map(|s| self.write_stream(s)).collect();
        self.write_manifest(serde_json::Value::Array(streams), closed);
    }

    pub fn write_manifest(&self, streams: serde_json::Value, closed: bool) {
        self.write_manifest_incomplete(streams, closed, &[]);
    }

    /// The manifest with the reasons the recorder lists for an incomplete
    /// recording.
    pub fn write_manifest_incomplete(
        &self,
        streams: serde_json::Value,
        closed: bool,
        incomplete: &[&str],
    ) {
        let manifest = serde_json::json!({
            "schema": "reb-recording-manifest-v1", "session_id": "42",
            "closed": closed, "incomplete": incomplete, "streams": streams,
        });
        fs::create_dir_all(self.session().join("recording")).unwrap();
        fs::write(
            self.session().join("recording/manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }
}
