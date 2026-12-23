//! One connection's messages, read from the segments of its log. Every message
//! has a position: how many messages of both directions started before it. The
//! segment records say how many started before each segment, so a position
//! names its segment without reading the ones before it. A message whose
//! segment is not stored keeps its place and is said to be missing.
use super::{
    log::{DROPPED, Entries, FAILED, MESSAGE, PAGE_CLOSE, SERVER_CLOSE, WIRE_SIZES, header},
    records::u64_at,
    store::{Connection, Part, RECORD_MISSING},
};
use crate::{
    artifact_lookup,
    error::{Error, Result, check_cancelled},
    evidence,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::atomic::AtomicBool,
    time::Instant,
};

pub(super) const WHAT: &str = "The WebSocket read";
/// The manifest names no artifact for a segment whose record does. While the
/// session runs the receiver may still confirm it.
pub(crate) const NOT_IN_STORE: &str = "not_in_store";
/// Segments read past a page to find what its messages took on the wire. The
/// network names those sizes in batches, so they can stand a little later.
const SIZES_AHEAD: usize = 4;
const SIZES_AHEAD_BYTES: u64 = 16 << 20;

/// Segments searched from the end for how the connection ended.
const ENDING_SEGMENTS: usize = 4;

/// A message as a list shows it.
#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub(crate) position: u64,
    pub(crate) direction: usize,
    pub(crate) number: u64,
    /// 1 text, 2 binary.
    pub(crate) opcode: u8,
    pub(crate) time_ns: u64,
    pub(crate) end_ns: u64,
    /// Bytes it held, as far as they are known.
    pub(crate) length: u64,
    /// Bytes of it the store has.
    pub(crate) stored: u64,
    /// The log keeps what messages held.
    pub(crate) kept: bool,
    /// Its last part was seen.
    pub(crate) finished: bool,
    /// Why part of it is missing.
    pub(crate) lost: Option<String>,
    pub(crate) wire: Option<u64>,
    pub(crate) preview: Vec<u8>,
}

/// What one place of the list holds.
#[derive(Clone, Debug)]
pub(crate) enum Item {
    Message(Message),
    /// Messages that started in a part of the log that is not stored: how many
    /// of each direction, from which number on, and why.
    Lost {
        position: u64,
        ranges: [(u64, u64); 2],
        reason: String,
    },
}
impl Item {
    /// The position after the last message it stands for.
    pub(crate) fn end(&self) -> u64 {
        match self {
            Self::Message(message) => message.position + 1,
            Self::Lost {
                position, ranges, ..
            } => position + ranges[0].1 + ranges[1].1,
        }
    }
}

/// A close, or the end the page was told of, as the log holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ending {
    pub(crate) kind: &'static str,
    pub(crate) time_ns: u64,
    /// The close code, when there was one.
    pub(crate) code: Option<u32>,
    pub(crate) net_error: Option<i32>,
    pub(crate) clean: Option<bool>,
    /// The reason given, or the message of a failure. None when it was not
    /// kept.
    pub(crate) reason: Option<String>,
}

/// The log of one connection, and the one segment of it read last.
pub(crate) struct Log<'a> {
    root: &'a Path,
    pub(crate) connection: Connection,
    pub(crate) parts: Vec<Part>,
    cancelled: &'a AtomicBool,
    held: Option<(usize, std::result::Result<Vec<u8>, String>)>,
}

impl<'a> Log<'a> {
    pub(crate) fn new(
        root: &'a Path,
        connection: Connection,
        parts: Vec<Part>,
        cancelled: &'a AtomicBool,
    ) -> Self {
        Self {
            root,
            connection,
            parts,
            cancelled,
            held: None,
        }
    }

    /// Positions there are: one for each message that started.
    pub(crate) fn total(&self) -> u64 {
        self.parts
            .last()
            .map_or(0, |part| part.position() + part.started())
    }

    /// The bytes of a part, verified against its record, or why there are
    /// none. Only a read that was given up on is an error.
    pub(crate) fn open(&mut self, at: usize) -> Result<std::result::Result<&[u8], String>> {
        if self.held.as_ref().is_none_or(|(held, _)| *held != at) {
            check_cancelled(self.cancelled, WHAT)?;
            // The last segment goes before the next is read, so one is held.
            self.held = None;
            self.held = Some((at, self.read(at)?));
        }
        let (_, read) = self.held.as_ref().expect("just read");
        Ok(match read {
            Ok(bytes) => Ok(bytes),
            Err(reason) => Err(reason.clone()),
        })
    }

    fn read(&self, at: usize) -> Result<std::result::Result<Vec<u8>, String>> {
        let part = &self.parts[at];
        if let Some(reason) = &part.lost {
            return Ok(Err(reason.clone()));
        }
        let id = part.artifact.to_string();
        let deadline = Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
        let mut found = artifact_lookup::find_many(self.root, &[&id], deadline)?;
        let Some(artifact) = found.remove(&id) else {
            return Ok(Err(NOT_IN_STORE.into()));
        };
        if artifact["kind"] != "websocket_messages"
            || artifact["sha256"].as_str() != Some(hex::encode(part.sha256).as_str())
        {
            return Ok(Err("other_content".into()));
        }
        let Ok(bytes) = evidence::read(self.root, &artifact) else {
            return Ok(Err("file_damaged".into()));
        };
        let first = part.ranges.map(|range| range.first);
        Ok(if header(&bytes) == Some((part.index, first)) {
            Ok(bytes)
        } else {
            Err("log_malformed".into())
        })
    }

    /// The part a position falls into.
    fn part_at(&self, position: u64) -> usize {
        self.parts
            .partition_point(|part| part.position() + part.started() <= position)
    }

    /// Up to `limit` items from `offset` on.
    pub(crate) fn page(&mut self, offset: u64, limit: usize, preview: usize) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        let mut at = self.part_at(offset);
        while at < self.parts.len() && items.len() < limit {
            let part = &self.parts[at];
            let (base, started) = (part.position(), part.started());
            let skip = offset.saturating_sub(base);
            let wanted: Vec<u64> = (skip..started).take(limit - items.len()).collect();
            if !wanted.is_empty() {
                self.items(at, &wanted, preview, &mut items)?;
                // A run that is not stored is named whole, however long it is.
                if let Some(Item::Lost {
                    position, ranges, ..
                }) = items.last_mut()
                {
                    let rest = started - (*position - base + ranges[0].1 + ranges[1].1);
                    let sent =
                        (self.parts[at].ranges[0].end() - ranges[0].0 - ranges[0].1).min(rest);
                    ranges[0].1 += sent;
                    ranges[1].1 += rest - sent;
                }
            }
            at += 1;
        }
        self.finish(&mut items)?;
        Ok(items)
    }

    /// How many of the ascending `positions` a page of `limit` takes. A run of
    /// messages that are not stored is one item, so it is taken whole.
    pub(crate) fn take(&self, positions: &[u64], limit: usize) -> usize {
        let mut taken = positions.len().min(limit);
        let Some(last) = taken.checked_sub(1).map(|at| positions[at]) else {
            return 0;
        };
        let Some(part) = self.parts.get(self.part_at(last)) else {
            return taken;
        };
        if part.lost.is_some() {
            let end = part.position() + part.started();
            taken += positions[taken..]
                .iter()
                .zip(last + 1..end)
                .take_while(|(position, next)| **position == *next)
                .count();
        }
        taken
    }

    /// The items at these positions, which ascend.
    pub(crate) fn at(&mut self, positions: &[u64], preview: usize) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        let mut rest = positions;
        while let Some(first) = rest.first() {
            let at = self.part_at(*first);
            let Some(part) = self.parts.get(at) else {
                break;
            };
            let (base, end) = (part.position(), part.position() + part.started());
            let split = rest.partition_point(|position| *position < end);
            let wanted: Vec<u64> = rest[..split]
                .iter()
                .map(|position| position - base)
                .collect();
            self.items(at, &wanted, preview, &mut items)?;
            rest = &rest[split..];
        }
        self.finish(&mut items)?;
        Ok(items)
    }

    /// The items of one part at `wanted`, places counted from its first
    /// message. Messages the part should hold and does not are one item for
    /// each run of `wanted`.
    fn items(
        &mut self,
        at: usize,
        wanted: &[u64],
        preview: usize,
        items: &mut Vec<Item>,
    ) -> Result<()> {
        let part = self.parts[at].clone();
        let (messages, found, reason) = match self.open(at)? {
            Err(reason) => (Vec::new(), [0; 2], reason),
            Ok(bytes) => {
                let (messages, found) = messages(bytes, &part, wanted, preview);
                let reason = if part.cut {
                    "captured_cut"
                } else {
                    "log_damaged"
                };
                (messages, found, reason.to_owned())
            }
        };
        items.extend(messages.into_iter().map(Item::Message));
        // What follows the last message found: sent first, then received.
        let there = found[0] + found[1];
        let rest = [0, 1].map(|d| part.ranges[d].started.saturating_sub(found[d]));
        let mut left = &wanted[wanted.partition_point(|place| *place < there)..];
        while let Some(first) = left.first() {
            let run = left
                .iter()
                .zip(*first..)
                .take_while(|(place, next)| *place == next)
                .count();
            let (from, to) = (first - there, left[run - 1] + 1 - there);
            let sent = (from.min(rest[0]), to.min(rest[0]));
            let received = (from.max(rest[0]) - rest[0], to.max(rest[0]) - rest[0]);
            items.push(Item::Lost {
                position: part.position() + first,
                ranges: [
                    (part.ranges[0].first + found[0] + sent.0, sent.1 - sent.0),
                    (
                        part.ranges[1].first + found[1] + received.0,
                        received.1 - received.0,
                    ),
                ],
                reason: reason.clone(),
            });
            left = &left[run..];
        }
        Ok(())
    }

    /// Follows messages that run on into later segments, and finds what each
    /// took on the wire.
    fn finish(&mut self, items: &mut [Item]) -> Result<()> {
        let mut wanted = [Vec::new(), Vec::new()];
        for item in items.iter_mut() {
            let Item::Message(message) = item else {
                continue;
            };
            let at = self.part_at(message.position);
            if !message.finished && message.lost.is_none() {
                self.follow(at, message)?;
            }
            wanted[message.direction].push((message.number, at));
        }
        let deflate = self.connection.opened.as_ref().map(|opened| opened.deflate);
        let wire = if deflate == Some(true) {
            self.wire_sizes(&wanted)?
        } else {
            HashMap::new()
        };
        for item in items.iter_mut() {
            if let Item::Message(message) = item {
                message.wire = match deflate {
                    Some(true) => wire.get(&(message.direction, message.number)).copied(),
                    // Without compression the two sizes are the same.
                    Some(false) => message.finished.then_some(message.length),
                    None => None,
                };
            }
        }
        Ok(())
    }

    /// The sizes on the wire of these messages of each direction, each with
    /// the part it began in and in the order of their numbers. They stand in
    /// that part or in one of the next few.
    fn wire_sizes(
        &mut self,
        wanted: &[Vec<(u64, usize)>; 2],
    ) -> Result<HashMap<(usize, u64), u64>> {
        let mut wire = HashMap::new();
        let mut read = HashSet::new();
        for (direction, messages) in wanted.iter().enumerate() {
            for (number, from) in messages {
                let mut ahead = 0u64;
                for at in *from..self.parts.len().min(from + 1 + SIZES_AHEAD) {
                    if wire.contains_key(&(direction, *number)) || ahead > SIZES_AHEAD_BYTES {
                        break;
                    }
                    if read.insert(at)
                        && let Ok(bytes) = self.open(at)?
                    {
                        collect_sizes(bytes, wanted, &mut wire);
                    }
                    ahead += self.parts[at].ranges.iter().map(|r| r.bytes).sum::<u64>();
                }
            }
        }
        Ok(wire)
    }

    /// Adds what later segments hold of a message that began in part `at`.
    /// A segment it only runs through is not read: its record says how long the
    /// piece is.
    fn follow(&mut self, at: usize, message: &mut Message) -> Result<()> {
        let direction = message.direction;
        if self.parts[at].cut {
            message.lost = Some("captured_cut".into());
        }
        for next in at + 1..self.parts.len() {
            let piece = self.piece(next, direction, message.number)?;
            message.length = message.length.saturating_add(piece.length.unwrap_or(0));
            match piece.lost {
                Some(reason) => {
                    message.lost.get_or_insert(reason);
                }
                None if message.kept => message.stored += piece.length.unwrap_or(0),
                None => {}
            }
            if let Some(time) = piece.end_ns {
                message.end_ns = time;
            }
            if piece.last {
                message.finished = true;
                break;
            }
        }
        Ok(())
    }

    /// What part `at` holds of a message that began before it.
    fn piece(&mut self, at: usize, direction: usize, number: u64) -> Result<Piece> {
        let part = &self.parts[at];
        let range = part.ranges[direction];
        let (runs_through, record) = (
            range.started == 0 && range.finished == 0,
            part.lost.as_deref() == Some(RECORD_MISSING),
        );
        // Everything of the direction in a segment where no other message
        // of it starts belongs to this one.
        let alone = (range.started == 0 && !record).then_some(range.bytes);
        if part.lost.is_some() || (runs_through && !part.cut) {
            return Ok(Piece {
                length: alone,
                lost: part.lost.clone(),
                last: range.started > 0 || range.finished > 0,
                end_ns: None,
            });
        }
        let cut = part.cut;
        Ok(match self.open(at)? {
            Err(reason) => Piece {
                length: alone,
                lost: Some(reason),
                last: !runs_through,
                end_ns: None,
            },
            Ok(bytes) => {
                let mut piece = Piece {
                    length: Some(0),
                    lost: None,
                    last: false,
                    end_ns: None,
                };
                for entry in Entries::new(bytes).filter(|entry| {
                    entry.kind == MESSAGE && entry.direction == direction && entry.message == number
                }) {
                    piece.length = piece.length.map(|length| length + entry.length);
                    piece.end_ns = Some(entry.time_ns);
                    piece.last = entry.last();
                    if entry.kept() && (entry.held as u64) < entry.length {
                        piece.lost = Some("captured_cut".into());
                    }
                }
                if cut && !piece.last {
                    piece.lost = Some("captured_cut".into());
                }
                piece
            }
        })
    }

    /// The closes and the end, in order, and whether every one of them was
    /// found. They stand last, but a side that asked to close can still be sent
    /// messages for a while, so a few segments are searched from the end.
    pub(crate) fn endings(&mut self) -> Result<(Vec<Ending>, bool)> {
        // The close that ended it, and whether the page was told of an end.
        let (close, told) = match self.connection.closed.as_ref().map(|end| end.closer) {
            Some(1) => (Some(PAGE_CLOSE), true),
            Some(2) => (Some(SERVER_CLOSE), true),
            Some(3) => (None, true),
            _ => (None, false),
        };
        let (mut endings, mut lost) = (Vec::new(), false);
        let (mut closed, mut ended) = (close.is_none(), !told);
        for at in (0..self.parts.len()).rev().take(ENDING_SEGMENTS) {
            let Ok(bytes) = self.open(at)? else {
                lost = true;
                continue;
            };
            let mut held = Vec::new();
            for entry in Entries::new(bytes) {
                let (kind, network) = match entry.kind {
                    PAGE_CLOSE => ("page_close", false),
                    SERVER_CLOSE => ("server_close", false),
                    DROPPED => ("dropped", false),
                    FAILED => ("failed", true),
                    _ => continue,
                };
                closed |= close == Some(entry.kind);
                ended |= matches!(entry.kind, DROPPED | FAILED);
                held.push(Ending {
                    kind,
                    time_ns: entry.time_ns,
                    code: (!network && entry.code != 0).then_some(entry.code),
                    net_error: (network && entry.code != 0).then_some(entry.code as i32),
                    clean: (entry.kind == DROPPED).then(|| entry.clean()),
                    reason: (entry.kept() || entry.length == 0)
                        .then(|| String::from_utf8_lossy(entry.bytes(bytes)).into_owned()),
                });
            }
            endings.splice(0..0, held);
            if closed && ended {
                break;
            }
        }
        let searched = self.parts.len() <= ENDING_SEGMENTS;
        Ok((endings, !lost && (searched || (closed && ended))))
    }

    /// Where a message began, when the connection had it.
    pub(crate) fn part_of(&self, direction: usize, number: u64) -> Option<usize> {
        let at = self
            .parts
            .partition_point(|part| part.ranges[direction].end() <= number);
        (at < self.parts.len() && self.parts[at].ranges[direction].first <= number).then_some(at)
    }

    /// The message with this number, or None when its first part is not
    /// stored.
    pub(crate) fn message(
        &mut self,
        direction: usize,
        number: u64,
    ) -> Result<std::result::Result<Message, String>> {
        let Some(at) = self.part_of(direction, number) else {
            return Err(Error::new(
                404,
                format!(
                    "The connection has no {} message {number}: it has {} so far",
                    super::records::DIRECTIONS[direction],
                    self.connection.messages[direction]
                ),
            ));
        };
        let part = self.parts[at].clone();
        let place = match self.open(at)? {
            Err(reason) => return Ok(Err(reason)),
            Ok(bytes) => Entries::new(bytes)
                .filter(|entry| entry.kind == MESSAGE && entry.first())
                .position(|entry| entry.direction == direction && entry.message == number),
        };
        let Some(place) = place else {
            let reason = if part.cut {
                "captured_cut"
            } else {
                "log_damaged"
            };
            return Ok(Err(reason.into()));
        };
        let mut items = Vec::new();
        self.items(at, &[place as u64], 0, &mut items)?;
        self.finish(&mut items)?;
        match items.pop() {
            Some(Item::Message(message)) => Ok(Ok(message)),
            _ => Ok(Err("log_damaged".into())),
        }
    }

    /// The bytes of a message from `offset`, at most `limit`, as `copy` gives
    /// them.
    pub(crate) fn bytes(
        &mut self,
        message: &Message,
        offset: u64,
        limit: usize,
    ) -> Result<(Vec<u8>, Vec<Hole>)> {
        let mut selected = Vec::new();
        let holes = self.copy(
            message,
            offset,
            offset.saturating_add(limit as u64),
            |bytes| {
                selected.extend_from_slice(bytes);
            },
        )?;
        Ok((selected, holes))
    }

    /// Hands `put` the bytes of a message from `offset` to `end`, never past a
    /// place where its bytes are missing, and answers with the holes it has.
    /// One segment is in memory at a time, so a message of any size is read.
    pub(crate) fn copy(
        &mut self,
        message: &Message,
        offset: u64,
        end: u64,
        mut put: impl FnMut(&[u8]),
    ) -> Result<Vec<Hole>> {
        let (direction, number) = (message.direction, message.number);
        let start = self.part_at(message.position);
        let (mut holes, mut reached) = (Vec::new(), 0u64);
        let mut open = true;
        for at in start..self.parts.len() {
            let range = self.parts[at].ranges[direction];
            let through = at > start && range.started == 0 && range.finished == 0;
            let known = through && !self.parts[at].cut && self.parts[at].lost.is_none();
            let mut last = at > start && !through;
            if known && (reached + range.bytes <= offset || reached >= end || !open) {
                reached += range.bytes;
                continue;
            }
            match self.open(at)? {
                Ok(bytes) => {
                    last = false;
                    for entry in Entries::new(bytes).filter(|entry| {
                        entry.kind == MESSAGE
                            && entry.direction == direction
                            && entry.message == number
                    }) {
                        let held = entry.bytes(bytes);
                        if open {
                            let from = offset.saturating_sub(reached).min(held.len() as u64);
                            let to = end.saturating_sub(reached).min(held.len() as u64);
                            if to > from {
                                put(&held[from as usize..to as usize]);
                            }
                        }
                        reached += entry.length;
                        let short = entry.length - entry.held as u64;
                        if short > 0 {
                            let reason = if entry.kept() {
                                "captured_cut"
                            } else {
                                "not_kept"
                            };
                            hole(&mut holes, reached - short, Some(short), reason);
                            open &= offset >= reached;
                        }
                        last = entry.last();
                    }
                    // Another message of the direction means this one ended.
                    last |= at > start && !through;
                }
                Err(reason) => {
                    let part = &self.parts[at];
                    let record = part.lost.as_deref() == Some(RECORD_MISSING);
                    let length = (range.started == 0 && !record).then_some(range.bytes);
                    hole(&mut holes, reached, length, &reason);
                    let Some(length) = length else {
                        // Where it goes on is not known.
                        break;
                    };
                    reached += length;
                    open &= offset >= reached;
                }
            }
            if last {
                break;
            }
        }
        Ok(holes)
    }
}

/// Takes the sizes one segment names for the messages in `wanted`.
fn collect_sizes(
    bytes: &[u8],
    wanted: &[Vec<(u64, usize)>; 2],
    wire: &mut HashMap<(usize, u64), u64>,
) {
    for entry in Entries::new(bytes).filter(|entry| entry.kind == WIRE_SIZES) {
        let sizes = entry.bytes(bytes).as_chunks::<8>().0;
        let wanted = &wanted[entry.direction];
        let first = wanted.partition_point(|(number, _)| *number < entry.message);
        for (number, _) in &wanted[first..] {
            let Some(size) = usize::try_from(number - entry.message)
                .ok()
                .and_then(|at| sizes.get(at))
            else {
                break;
            };
            wire.insert((entry.direction, *number), u64_at(size, 0));
        }
    }
}

/// Bytes of a message that are not stored: where they start, how many they
/// are when that is known, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hole {
    pub(crate) offset: u64,
    pub(crate) length: Option<u64>,
    pub(crate) reason: String,
}

/// Adds a hole, or widens the one it follows on from for the same reason.
fn hole(holes: &mut Vec<Hole>, offset: u64, length: Option<u64>, reason: &str) {
    if let Some(held) = holes.last_mut()
        && held.reason == reason
        && held
            .length
            .is_some_and(|length| held.offset + length == offset)
    {
        held.length = held.length.zip(length).map(|(held, more)| held + more);
        return;
    }
    holes.push(Hole {
        offset,
        length,
        reason: reason.into(),
    });
}

struct Piece {
    /// None where the record does not say.
    length: Option<u64>,
    lost: Option<String>,
    last: bool,
    end_ns: Option<u64>,
}

/// The messages that start in a segment at the places `wanted`, and how many of
/// each direction start in it at all. A message that runs on is not finished.
fn messages(bytes: &[u8], part: &Part, wanted: &[u64], preview: usize) -> (Vec<Message>, [u64; 2]) {
    let mut messages: Vec<Message> = Vec::with_capacity(wanted.len());
    let (mut found, mut current) = ([0u64; 2], [None::<usize>; 2]);
    let mut next = 0;
    for entry in Entries::new(bytes).filter(|entry| entry.kind == MESSAGE) {
        let d = entry.direction;
        if entry.first() {
            let place = found[0] + found[1];
            found[d] += 1;
            current[d] = None;
            if wanted.get(next) == Some(&place) {
                next += 1;
                current[d] = Some(messages.len());
                messages.push(Message {
                    position: part.position() + place,
                    direction: d,
                    number: entry.message,
                    opcode: entry.opcode,
                    time_ns: entry.time_ns,
                    end_ns: entry.time_ns,
                    length: 0,
                    stored: 0,
                    kept: entry.kept(),
                    finished: false,
                    lost: None,
                    wire: None,
                    preview: Vec::new(),
                });
            }
        }
        let Some(message) = current[d].map(|at| &mut messages[at]) else {
            continue;
        };
        if message.number != entry.message {
            continue;
        }
        let held = entry.bytes(bytes);
        message.length += entry.length;
        message.stored += held.len() as u64;
        message.end_ns = entry.time_ns;
        if entry.kept() && (held.len() as u64) < entry.length {
            message.lost = Some("captured_cut".into());
        }
        let room = preview
            .saturating_sub(message.preview.len())
            .min(held.len());
        message.preview.extend_from_slice(&held[..room]);
        if entry.last() {
            message.finished = true;
            current[d] = None;
        }
    }
    (messages, found)
}
