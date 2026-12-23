//! One segment of a message log, as WebSocketLogReader of
//! include/reb/websocket.hpp walks it.
use super::records::{Range, u32_at, u64_at};

const MAGIC: &[u8; 8] = b"REBWSLOG";
const HEADER: usize = 32;
const HEAD: usize = 32;
pub(super) const MESSAGE: u8 = 1;
pub(super) const WIRE_SIZES: u8 = 2;
pub(super) const PAGE_CLOSE: u8 = 3;
pub(super) const SERVER_CLOSE: u8 = 4;
pub(super) const DROPPED: u8 = 5;
pub(super) const FAILED: u8 = 6;

/// One entry; its bytes stay in the segment.
#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub(super) kind: u8,
    /// 0 sent, 1 received, for the kinds that have one.
    pub(super) direction: usize,
    pub(super) opcode: u8,
    flags: u8,
    pub(super) code: u32,
    /// The message's number in its direction.
    pub(super) message: u64,
    pub(super) time_ns: u64,
    pub(super) length: u64,
    at: usize,
    /// Bytes of it the segment holds: `length`, 0 when they were not kept, and
    /// less where the segment is cut inside it.
    pub(super) held: usize,
}
impl Entry {
    /// The log keeps its bytes, here or in the part that was cut off.
    pub(super) fn kept(&self) -> bool {
        self.flags & 1 != 0
    }
    pub(super) fn first(&self) -> bool {
        self.flags & 2 != 0
    }
    pub(super) fn last(&self) -> bool {
        self.flags & 4 != 0
    }
    pub(super) fn clean(&self) -> bool {
        self.flags & 8 != 0
    }
    /// Where its bytes start in the segment.
    pub(super) fn place(&self) -> usize {
        self.at
    }
    pub(super) fn bytes<'a>(&self, segment: &'a [u8]) -> &'a [u8] {
        &segment[self.at..self.at + self.held]
    }
}

/// The index a segment's header names and how many messages of each direction
/// started before it, or None when the bytes are no segment.
pub(super) fn header(segment: &[u8]) -> Option<(u64, [u64; 2])> {
    (segment.len() >= HEADER && &segment[..8] == MAGIC && segment[8..12] == [1, 0, HEAD as u8, 0])
        .then(|| {
            (
                u64::from(u32_at(segment, 12)),
                [u64_at(segment, 16), u64_at(segment, 24)],
            )
        })
}

/// Walks the entries of one segment. An entry that is none ends the walk, as
/// does one the segment does not hold whole.
pub(super) struct Entries<'a> {
    segment: &'a [u8],
    at: usize,
    stopped: bool,
}
impl<'a> Entries<'a> {
    pub(super) fn new(segment: &'a [u8]) -> Self {
        Self {
            segment,
            at: HEADER,
            stopped: false,
        }
    }
    /// Every byte belongs to a valid entry.
    #[cfg(test)]
    pub(super) fn whole(&self) -> bool {
        !self.stopped && self.at == self.segment.len()
    }
}
impl Iterator for Entries<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        if self.stopped || self.segment.len() - self.at < HEAD {
            return None;
        }
        let head = &self.segment[self.at..self.at + HEAD];
        let mut entry = Entry {
            kind: head[0],
            direction: usize::from(head[1] == 2),
            opcode: head[2],
            flags: head[3],
            code: u32_at(head, 4),
            message: u64_at(head, 8),
            time_ns: u64_at(head, 16),
            length: u64_at(head, 24),
            at: self.at + HEAD,
            held: 0,
        };
        let directed = matches!(head[1], 1 | 2);
        let valid = entry.time_ns != 0
            && entry.flags & !15 == 0
            && match entry.kind {
                MESSAGE => {
                    directed && matches!(entry.opcode, 1 | 2) && entry.code == 0 && !entry.clean()
                }
                WIRE_SIZES => {
                    directed && entry.kept() && entry.length != 0 && entry.length.is_multiple_of(8)
                }
                // A later version may add kinds, whose bytes are skipped.
                0 => false,
                _ => true,
            };
        if !valid {
            self.stopped = true;
            return None;
        }
        if entry.kept() {
            let left = self.segment.len() - entry.at;
            entry.held = usize::try_from(entry.length)
                .unwrap_or(usize::MAX)
                .min(left);
            self.stopped = entry.length > left as u64;
        }
        self.at = entry.at + entry.held;
        Some(entry)
    }
}

/// The message entries of a segment whose record counts `ranges`. One that
/// starts a message has the message's place among those that start in the
/// segment. A message past what the record counts is damage and left out, since
/// its place is that of one in the next segment.
pub(super) fn messages(
    segment: &[u8],
    ranges: [Range; 2],
) -> impl Iterator<Item = (Entry, Option<u64>)> + '_ {
    let (mut found, mut counted) = ([0u64; 2], [true; 2]);
    Entries::new(segment)
        .filter(|entry| entry.kind == MESSAGE)
        .filter_map(move |entry| {
            let d = entry.direction;
            let place = entry.first().then_some(found[0] + found[1]);
            if entry.first() {
                counted[d] = found[d] < ranges[d].started;
                found[d] += u64::from(counted[d]);
            }
            counted[d].then_some((entry, place))
        })
}
