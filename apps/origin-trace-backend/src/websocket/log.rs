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
    /// Of a message: an entry was refused after the last part of its direction,
    /// so a part can be missing before this one.
    pub(super) broken: bool,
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

/// Walks the entries of one segment. One that breaks a rule of the log is passed
/// over and counted while its length still fits. What a refused entry was is not
/// known, so a part of a message of either direction can be missing there.
pub(super) struct Entries<'a> {
    segment: &'a [u8],
    at: usize,
    stopped: bool,
    refused: u64,
    gap: [bool; 2],
}
impl<'a> Entries<'a> {
    pub(super) fn new(segment: &'a [u8]) -> Self {
        Self {
            segment,
            at: HEADER,
            stopped: false,
            refused: 0,
            gap: [false; 2],
        }
    }
    /// Every byte read so far belongs to a valid entry, and none is left.
    pub(super) fn whole(&self) -> bool {
        !self.stopped && self.refused == 0 && self.at == self.segment.len()
    }
    /// Entries passed over.
    #[cfg(test)]
    pub(super) fn refused(&self) -> u64 {
        self.refused
    }
    /// A part can be missing after the last one that was read of a direction.
    pub(super) fn gap(&self, direction: usize) -> bool {
        self.gap[direction]
    }
    /// The rest of the segment cannot be read.
    fn stop(&mut self) {
        (self.stopped, self.gap) = (true, [true; 2]);
    }
}
impl Iterator for Entries<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        while !self.stopped && self.at < self.segment.len() {
            let Some(head) = self.segment[self.at..].first_chunk::<HEAD>() else {
                self.stop();
                break;
            };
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
                broken: false,
            };
            let directed = matches!(head[1], 1 | 2);
            let valid = entry.time_ns != 0
                && entry.flags & !15 == 0
                && match entry.kind {
                    MESSAGE => {
                        directed
                            && matches!(entry.opcode, 1 | 2)
                            && entry.code == 0
                            && !entry.clean()
                    }
                    WIRE_SIZES => {
                        directed
                            && entry.kept()
                            && entry.length != 0
                            && entry.length.is_multiple_of(8)
                    }
                    // A later version may add kinds, whose bytes are skipped.
                    0 => false,
                    _ => true,
                };
            let left = self.segment.len() - entry.at;
            let stored = if entry.kept() { entry.length } else { 0 };
            let fits = stored <= left as u64;
            if !valid && !fits {
                self.stop();
                break;
            }
            entry.held = if fits { stored as usize } else { left };
            self.at = entry.at + entry.held;
            if !valid {
                self.refused += 1;
                self.gap = [true; 2];
                continue;
            }
            if entry.kind == MESSAGE {
                entry.broken = std::mem::take(&mut self.gap[entry.direction]);
            }
            if !fits {
                self.stop();
            }
            return Some(entry);
        }
        None
    }
}

/// Messages that should start in a segment and are not there: the place of the
/// first, and by direction how many before them start in the segment and how many
/// they are. Those the page sent stand before those it received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Missing {
    pub(super) place: u64,
    pub(super) before: [u64; 2],
    pub(super) counts: [u64; 2],
}
impl Missing {
    /// What is left of `ranges` after the messages `found` of each direction.
    pub(super) fn after(found: [u64; 2], ranges: &[Range; 2]) -> Self {
        Self {
            place: found[0] + found[1],
            before: found,
            counts: [0, 1].map(|d| ranges[d].started.saturating_sub(found[d])),
        }
    }
    pub(super) fn end(&self) -> u64 {
        self.place + self.counts[0] + self.counts[1]
    }
}

/// The message entries of a segment whose record counts `ranges`. One that
/// starts a message has the message's place among those that start in the
/// segment. The numbers say where one is missing. A message past what the record
/// counts is damage and left out, since its place is that of one in the next
/// segment.
pub(super) struct Messages<'a> {
    entries: Entries<'a>,
    ranges: [Range; 2],
    found: [u64; 2],
    counted: [bool; 2],
    missing: Vec<Missing>,
}
pub(super) fn messages(segment: &[u8], ranges: [Range; 2]) -> Messages<'_> {
    Messages {
        entries: Entries::new(segment),
        ranges,
        found: [0; 2],
        counted: [true; 2],
        missing: Vec::new(),
    }
}
impl Messages<'_> {
    pub(super) fn gap(&self, direction: usize) -> bool {
        self.entries.gap(direction)
    }
    /// The messages that are not there, once the walk is at its end.
    pub(super) fn missing(mut self) -> Vec<Missing> {
        let rest = Missing::after(self.found, &self.ranges);
        if rest.end() > rest.place {
            self.missing.push(rest);
        }
        self.missing
    }
}
impl Iterator for Messages<'_> {
    type Item = (Entry, Option<u64>);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let entry = self.entries.find(|entry| entry.kind == MESSAGE)?;
            let d = entry.direction;
            if !entry.first() && self.counted[d] {
                return Some((entry, None));
            }
            let at = entry.message.checked_sub(self.ranges[d].first);
            let at = at
                .filter(|at| entry.first() && (self.found[d]..self.ranges[d].started).contains(at));
            self.counted[d] = at.is_some();
            let Some(at) = at else {
                self.entries.gap[d] = true;
                continue;
            };
            if at > self.found[d] {
                let mut missing = Missing::after(self.found, &self.ranges);
                missing.counts = [0; 2];
                missing.counts[d] = at - self.found[d];
                self.missing.push(missing);
            }
            self.found[d] = at;
            let place = self.found[0] + self.found[1];
            self.found[d] += 1;
            return Some((entry, Some(place)));
        }
    }
}

/// The parts a segment holds of one message, up to where one may be missing.
pub(super) struct Parts<'a> {
    entries: Entries<'a>,
    direction: usize,
    number: u64,
    /// It began, and its last part was not seen.
    open: bool,
    broken: bool,
}
/// `open` says whether the message began before this segment.
pub(super) fn parts(segment: &[u8], direction: usize, number: u64, open: bool) -> Parts<'_> {
    Parts {
        entries: Entries::new(segment),
        direction,
        number,
        open,
        broken: false,
    }
}
impl Parts<'_> {
    /// The walk ended where a part of the message may be missing.
    pub(super) fn broken(&self) -> bool {
        self.broken
    }
}
impl Iterator for Parts<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        if self.broken {
            return None;
        }
        let direction = self.direction;
        for entry in self.entries.by_ref() {
            if entry.kind != MESSAGE || entry.direction != direction {
                continue;
            }
            if entry.message == self.number && (entry.first() || !entry.broken) {
                self.open = !entry.last();
                return Some(entry);
            }
            // Another message of the direction ends this one.
            if entry.message == self.number || self.open {
                self.broken = true;
                return None;
            }
        }
        self.broken = self.open && self.entries.gap(direction);
        None
    }
}
