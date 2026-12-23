//! Logs made here, for what a recorded fixture cannot hold.
use super::Session;
use crate::websocket::{log, records::Range, store};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A segment as the browser writes it, and what its record counts.
pub(super) struct Writer {
    pub(super) bytes: Vec<u8>,
    pub(super) time_ns: u64,
    pub(super) ranges: [Range; 2],
}
impl Writer {
    pub(super) fn new(index: u32, first: [u64; 2]) -> Self {
        let mut bytes = b"REBWSLOG".to_vec();
        bytes.extend([1, 0, 32, 0]);
        bytes.extend(index.to_le_bytes());
        bytes.extend(first[0].to_le_bytes());
        bytes.extend(first[1].to_le_bytes());
        let ranges = first.map(|first| Range {
            first,
            ..Range::default()
        });
        Self {
            bytes,
            time_ns: 7,
            ranges,
        }
    }
    pub(super) fn entry(&mut self, kind: u8, direction: u8, flags: u8, number: u64, held: &[u8]) {
        if kind == log::MESSAGE {
            let range = &mut self.ranges[usize::from(direction == 2)];
            range.started += u64::from(flags & 2 != 0);
            range.finished += u64::from(flags & 4 != 0);
            range.bytes += held.len() as u64;
        }
        self.bytes.extend([kind, direction, 1, flags, 0, 0, 0, 0]);
        self.bytes.extend(number.to_le_bytes());
        self.bytes.extend(self.time_ns.to_le_bytes());
        self.bytes.extend((held.len() as u64).to_le_bytes());
        self.bytes.extend(held);
    }
    /// An entry the record counts and no reader takes: its opcode is none.
    pub(super) fn refused(&mut self, kind: u8, direction: u8, flags: u8, number: u64, held: &[u8]) {
        let at = self.bytes.len();
        self.entry(kind, direction, flags | 16, number, held);
        self.bytes[at + 2] = 9;
    }
}

pub(super) enum Made<'a> {
    /// The received message of this number.
    Text(u64),
    /// The sizes of the received messages from this number on.
    Sizes(u64, &'a [u64]),
}
use Made::{Sizes, Text};

/// A log made of `segments`: when each begins, in seconds, and its entries.
pub(super) fn made(
    segments: &[(u64, &[Made<'_>])],
) -> (Session, store::Connection, Vec<store::Part>) {
    let mut started = 0;
    let segments = segments
        .iter()
        .enumerate()
        .map(|(index, (seconds, entries))| {
            let mut writer = Writer::new(index as u32, [0, started]);
            writer.time_ns = seconds * 1_000_000_000;
            for entry in *entries {
                match entry {
                    Text(number) => {
                        assert_eq!(*number, started);
                        writer.entry(log::MESSAGE, 2, 7, started, b"text");
                        started += 1;
                    }
                    Sizes(number, sizes) => {
                        let sizes: Vec<u8> =
                            sizes.iter().flat_map(|size| size.to_le_bytes()).collect();
                        writer.entry(log::WIRE_SIZES, 2, 1, *number, &sizes);
                    }
                }
            }
            writer
        });
    written(segments.collect())
}

/// A stored log of these segments.
pub(super) fn written(segments: Vec<Writer>) -> (Session, store::Connection, Vec<store::Part>) {
    let session = Session::open("content");
    let socket = session.socket("chat");
    let manifest = session.artifacts().join("manifest.jsonl");
    let mut lines = std::fs::read_to_string(&manifest).unwrap();
    let model = socket.parts[0].clone();
    let id = model.artifact.to_string();
    let named = lines
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|artifact| artifact["artifact_id"] == id)
        .unwrap();
    let (mut parts, mut open) = (Vec::new(), [false; 2]);
    for (index, writer) in segments.into_iter().enumerate() {
        let digest = Sha256::digest(&writer.bytes);
        let path = format!("blobs/{}.bin", hex::encode(digest));
        std::fs::write(session.artifacts().join(&path), &writer.bytes).unwrap();
        let mut artifact = named.clone();
        artifact["artifact_id"] = (9000 + index).to_string().into();
        artifact["byte_size"] = writer.bytes.len().into();
        artifact["sha256"] = hex::encode(digest).into();
        artifact["content_path"] = path.into();
        lines.push_str(&format!("{artifact}\n"));
        let mut part = model.clone();
        (part.index, part.artifact) = (index as u64, 9000 + index as u64);
        (part.sha256, part.first_ns) = (digest.into(), Some(writer.time_ns));
        (part.ranges, part.continues) = (writer.ranges, open);
        open = [0, 1].map(|direction| part.goes_on(direction));
        parts.push(part);
    }
    std::fs::write(manifest, lines).unwrap();
    (session, socket.connection.unwrap(), parts)
}
