//! One connection's messages, read from the segments of its log. Every message
//! has a position: how many messages of both directions started before it. The
//! segment records say how many started before each segment, so a position
//! names its segment without reading the ones before it. A message whose
//! segment is not stored keeps its place and is said to be missing.
use super::{
    log::{self, DROPPED, Entries, FAILED, Missing, PAGE_CLOSE, SERVER_CLOSE, header},
    sizes::Wanted,
    store::{Connection, Part, RECORD_MISSING},
};
use crate::{
    artifact_lookup,
    error::{Error, Result, check_cancelled},
    evidence,
};
use std::{collections::HashMap, path::Path, sync::atomic::AtomicBool, time::Instant};

pub(super) const WHAT: &str = "The WebSocket read";
/// The manifest names no artifact for a segment whose record does. While the
/// session runs the receiver may still confirm it.
pub(crate) const NOT_IN_STORE: &str = "not_in_store";
/// All that came of a message is here, and its last part never did.
pub(crate) const UNFINISHED: &str = "unfinished";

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
    fn position(&self) -> u64 {
        match self {
            Self::Message(message) => message.position,
            Self::Lost { position, .. } => *position,
        }
    }
    /// The position after the last message it stands for.
    pub(crate) fn end(&self) -> u64 {
        match self {
            Self::Message(message) => message.position + 1,
            Self::Lost { position, .. } => position + self.count(),
        }
    }
    /// How many messages it stands for.
    pub(crate) fn count(&self) -> u64 {
        match self {
            Self::Message(_) => 1,
            Self::Lost { ranges, .. } => ranges[0].1 + ranges[1].1,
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
    /// Whether a message says what it took on the wire, which can stand in a
    /// segment nothing else is read from.
    wire: bool,
}

#[cfg(test)]
thread_local! {
    /// Segments this thread read.
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
            wire: true,
        }
    }

    /// For a reader that does not say what a message took on the wire.
    pub(crate) fn without_wire_sizes(mut self) -> Self {
        self.wire = false;
        self
    }

    /// Positions there are: one for each message that started.
    pub(crate) fn total(&self) -> u64 {
        self.parts.last().map_or(0, Part::end)
    }

    /// The bytes of a part, verified against its record, or why there are
    /// none. Only a read that was given up on is an error.
    pub(crate) fn open(&mut self, at: usize) -> Result<std::result::Result<&[u8], String>> {
        if self.held.as_ref().is_none_or(|(held, _)| *held != at) {
            check_cancelled(self.cancelled, WHAT)?;
            // The last segment goes before the next is read, so one is held.
            self.held = None;
            #[cfg(test)]
            READS.set(READS.get() + 1);
            self.held = Some((at, self.read(at)?));
        }
        let (_, read) = self.held.as_ref().expect("just read");
        Ok(match read {
            Ok(bytes) => Ok(bytes),
            Err(reason) => Err(reason.clone()),
        })
    }

    /// Whether the store has the artifact of any of these parts.
    pub(super) fn any_stored(&self, parts: &[usize]) -> Result<bool> {
        let ids: Vec<String> = parts
            .iter()
            .map(|at| self.parts[*at].artifact.to_string())
            .collect();
        let named: Vec<&str> = ids.iter().map(String::as_str).collect();
        let deadline = Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
        Ok(!artifact_lookup::find_many(self.root, &named, deadline)?.is_empty())
    }

    /// The first position whose message a later read can give another way while
    /// the connection goes on: one that has not ended, or one in a segment the
    /// store does not have yet. The place behind the last when there is none.
    pub(crate) fn settled(&mut self) -> Result<u64> {
        let named = |part: &Part| part.lost.is_none().then(|| part.artifact.to_string());
        let ids: Vec<Option<String>> = self.parts.iter().map(named).collect();
        let asked: Vec<&str> = ids.iter().flatten().map(String::as_str).collect();
        let deadline = Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
        let found = artifact_lookup::find_many(self.root, &asked, deadline)?;
        let late = ids
            .iter()
            .position(|id| id.as_ref().is_some_and(|id| !found.contains_key(id)));
        let mut settled = late.map_or(self.total(), |at| self.parts[at].position());
        for direction in [0, 1] {
            let runs_into_it = late
                .map(|at| &self.parts[at])
                .filter(|part| part.continues[direction])
                .map(|part| part.ranges[direction].first);
            let goes_on = self
                .parts
                .last()
                .filter(|part| part.goes_on(direction))
                .map(|part| part.ranges[direction].end());
            for next in [runs_into_it, goes_on].into_iter().flatten() {
                if let Some(at) = next.checked_sub(1).and_then(|n| self.part_of(direction, n)) {
                    settled = settled.min(self.position_of(at, direction, next - 1)?);
                }
            }
        }
        Ok(settled)
    }

    /// Where a message that began in part `at` stands, or the first place it can
    /// have when the part is not stored.
    fn position_of(&mut self, at: usize, direction: usize, number: u64) -> Result<u64> {
        let part = self.parts[at].clone();
        let place = match self.open(at)? {
            Err(_) => None,
            Ok(bytes) => place(bytes, &part, direction, number),
        };
        Ok(part.position() + place.unwrap_or(0))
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
        self.parts.partition_point(|part| part.end() <= position)
    }

    /// Up to `limit` items from `offset` on.
    pub(crate) fn page(&mut self, offset: u64, limit: usize, preview: usize) -> Result<Vec<Item>> {
        self.at([(offset, self.total())], limit, preview)
    }

    /// Up to `limit` items at the places of `runs`, which ascend. A message is
    /// one item, and so is each run of them that is not stored.
    pub(crate) fn at(
        &mut self,
        runs: impl IntoIterator<Item = (u64, u64)>,
        limit: usize,
        preview: usize,
    ) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        let mut runs = runs.into_iter();
        let mut rest = runs.next();
        while let Some((from, _)) = rest
            && items.len() < limit
        {
            let at = self.part_at(from);
            let Some(part) = self.parts.get(at) else {
                break;
            };
            let (base, end) = (part.position(), part.end());
            // The runs in this part, their places counted from its first one.
            let mut wanted = Vec::new();
            while let Some(run) = rest.filter(|run| run.0 < end && wanted.len() < limit) {
                wanted.push((run.0 - base, run.1.min(end) - base));
                rest = if run.1 > end {
                    Some((end, run.1))
                } else {
                    runs.next()
                };
            }
            self.items(at, &wanted, limit, preview, &mut items)?;
        }
        self.finish(&mut items)?;
        Ok(items)
    }

    /// The items of one part at `wanted`, runs of places counted from its first
    /// message, until there are `limit`. Messages the part should hold and does
    /// not are one item for each run.
    fn items(
        &mut self,
        at: usize,
        wanted: &[(u64, u64)],
        limit: usize,
        preview: usize,
        items: &mut Vec<Item>,
    ) -> Result<()> {
        let part = self.parts[at].clone();
        let (messages, missing, reason) = match self.open(at)? {
            Err(reason) => {
                let all = Missing::after([0; 2], &part.ranges);
                (Vec::new(), vec![all], reason)
            }
            Ok(bytes) => {
                let (messages, missing) =
                    messages(bytes, &part, wanted, limit - items.len(), preview);
                (messages, missing, damage(&part).to_owned())
            }
        };
        let before = items.len();
        items.extend(messages.into_iter().map(Item::Message));
        for missing in &missing {
            let first = wanted.partition_point(|run| run.1 <= missing.place);
            let runs = wanted[first..].iter();
            for (from, end) in runs.take_while(|run| run.0 < missing.end()).take(limit) {
                let from = (*from).max(missing.place);
                let (first, last) = (from - missing.place, end - missing.place);
                let [sent, received] = missing.counts;
                let last = last.min(sent + received);
                let runs = [
                    (first.min(sent), last.min(sent)),
                    (first.max(sent) - sent, last.max(sent) - sent),
                ];
                items.push(Item::Lost {
                    position: part.position() + from,
                    ranges: [0, 1].map(|d| {
                        let (first, last) = runs[d];
                        let number = part.ranges[d].first + missing.before[d];
                        (number + first, last - first)
                    }),
                    reason: reason.clone(),
                });
            }
        }
        items[before..].sort_by_key(Item::position);
        items.truncate(limit);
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
            let mut part = self.part_at(message.position);
            if !message.finished && message.lost.is_none() {
                part = self.follow(part, message)?;
            }
            if !message.finished && self.is_over() {
                message.lost.get_or_insert_with(|| UNFINISHED.into());
            }
            wanted[message.direction].push(Wanted {
                number: message.number,
                start_ns: message.time_ns,
                end_ns: message.end_ns,
                part,
            });
        }
        let opened = self.connection.opened.as_ref();
        let deflate = opened.map(|opened| opened.deflate);
        let past_the_end = [0, 1].map(|d| self.connection.sent_past_the_end(d));
        let recorded = opened.is_some_and(|opened| opened.deflate && opened.wire_observed);
        let wire = if self.wire && recorded {
            self.wire_sizes(&wanted)?
        } else {
            HashMap::new()
        };
        for item in items.iter_mut() {
            if let Item::Message(message) = item {
                message.wire = match deflate {
                    Some(true) => wire.get(&(message.direction, message.number)).copied(),
                    // Without compression the two sizes are the same.
                    Some(false) => (message.finished && !past_the_end[message.direction])
                        .then_some(message.length),
                    None => None,
                };
            }
        }
        Ok(())
    }

    /// Whether nothing more comes: the connection ended, or its capture did.
    pub(crate) fn is_over(&self) -> bool {
        self.connection.closed.is_some()
    }

    /// Adds what later segments hold of a message that began in part `at`, and
    /// answers with the part it was followed to.
    /// A segment it only runs through is not read: its record says how long the
    /// piece is.
    fn follow(&mut self, at: usize, message: &mut Message) -> Result<usize> {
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
            if let Some(finished) = piece.ends {
                message.finished = finished;
                return Ok(next);
            }
        }
        Ok(self.parts.len() - 1)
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
                ends: (!runs_through).then_some(true),
                end_ns: None,
            });
        }
        let cut = part.cut;
        Ok(match self.open(at)? {
            Err(reason) => Piece {
                length: alone,
                lost: Some(reason),
                ends: (!runs_through).then_some(true),
                end_ns: None,
            },
            Ok(bytes) => {
                let mut piece = Piece {
                    length: Some(0),
                    lost: None,
                    ends: None,
                    end_ns: None,
                };
                let mut parts = log::parts(bytes, direction, number, true);
                for entry in parts.by_ref() {
                    piece.length = piece.length.map(|length| length + entry.length);
                    piece.end_ns = Some(entry.time_ns);
                    piece.ends = entry.last().then_some(true);
                    if entry.kept() && (entry.held as u64) < entry.length {
                        piece.lost = Some("captured_cut".into());
                    }
                }
                if piece.ends.is_none() && (cut || parts.broken()) {
                    piece.lost = Some(damage(&self.parts[at]).into());
                    piece.ends = Some(false);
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
        let (mut endings, mut lost, mut whole) = (Vec::new(), false, true);
        let (mut closed, mut ended) = (close.is_none(), !told);
        for at in (0..self.parts.len()).rev().take(ENDING_SEGMENTS) {
            let Ok(bytes) = self.open(at)? else {
                lost = true;
                continue;
            };
            let mut held = Vec::new();
            let mut entries = Entries::new(bytes);
            for entry in entries.by_ref() {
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
            // What was passed over may have been one of them.
            whole &= entries.whole();
            endings.splice(0..0, held);
            if closed && ended {
                break;
            }
        }
        let searched = whole && self.parts.len() <= ENDING_SEGMENTS;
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
            Ok(bytes) => place(bytes, &part, direction, number),
        };
        let Some(place) = place else {
            return Ok(Err(damage(&part).into()));
        };
        let mut items = Vec::new();
        self.items(at, &[(place, place + 1)], 1, 0, &mut items)?;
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
                    let mut parts = log::parts(bytes, direction, number, at > start);
                    for entry in parts.by_ref() {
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
                    if parts.broken() && !self.parts[at].cut {
                        // Where it goes on is not known.
                        hole(&mut holes, reached, None, "log_damaged");
                        break;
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

/// The place a message has among those that start in the segment `bytes` of
/// `part`, or None when it is not there.
fn place(bytes: &[u8], part: &Part, direction: usize, number: u64) -> Option<u64> {
    log::messages(bytes, part.ranges).find_map(|(entry, place)| {
        place.filter(|_| entry.direction == direction && entry.message == number)
    })
}

/// Why a part of the log that is stored does not hold all its record says.
fn damage(part: &Part) -> &'static str {
    if part.cut {
        "captured_cut"
    } else {
        "log_damaged"
    }
}

struct Piece {
    /// None where the record does not say.
    length: Option<u64>,
    lost: Option<String>,
    /// The message goes no further: true when its end is in this part, false when
    /// a part of it may be missing here and the rest cannot be told.
    ends: Option<bool>,
    end_ns: Option<u64>,
}

/// The first `limit` messages that start in a segment at the places `wanted`,
/// and those that should start in it and are not there. A message that runs on is
/// not finished.
fn messages(
    bytes: &[u8],
    part: &Part,
    mut wanted: &[(u64, u64)],
    limit: usize,
    preview: usize,
) -> (Vec<Message>, Vec<Missing>) {
    let mut messages: Vec<Message> = Vec::new();
    let mut current = [None::<usize>; 2];
    let mut entries = log::messages(bytes, part.ranges);
    for (entry, place) in entries.by_ref() {
        let d = entry.direction;
        if let Some(at) = current[d].take_if(|_| entry.broken) {
            messages[at].lost = Some(damage(part).into());
        }
        if let Some(place) = place {
            current[d] = None;
            while wanted.first().is_some_and(|run| run.1 <= place) {
                wanted = &wanted[1..];
            }
            if messages.len() < limit && wanted.first().is_some_and(|run| run.0 <= place) {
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
    for (d, open) in current.iter().enumerate() {
        if let Some(at) = open.filter(|_| entries.gap(d)) {
            messages[at].lost = Some(damage(part).into());
        }
    }
    (messages, entries.missing())
}
