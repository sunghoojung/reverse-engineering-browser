//! Which messages of a connection match a filter. A scan reads the log's
//! segments in order, keeps the positions it found, and goes on from there on
//! the next call, so a page of a filtered list never starts over and a list
//! of an open connection grows with it.
use super::{
    log::{Entries, MESSAGE},
    read::{Log, NOT_IN_STORE, WHAT},
    store::Part,
};
use crate::error::{Error, Result, check_cancelled};
use regex::bytes::{Regex, RegexBuilder};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::Mutex,
    sync::atomic::AtomicBool,
    time::Instant,
};

/// Scans kept between calls, the ones read last. Each holds a position for
/// every match, so a million matches cost 8 MB.
const KEPT: usize = 8;

/// What a list of messages is narrowed to; nothing set lists them all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Filter {
    pub(crate) direction: Option<usize>,
    pub(crate) opcode: Option<u8>,
    pub(crate) min_size: Option<u64>,
    pub(crate) max_size: Option<u64>,
    pub(crate) from_ns: Option<u64>,
    pub(crate) to_ns: Option<u64>,
    pub(crate) text: Option<String>,
}
impl Filter {
    pub(crate) fn active(&self) -> bool {
        *self != Self::default()
    }
    /// What it asks can be said of a message whose bytes and size are gone.
    fn knows_lost(&self) -> bool {
        *self
            == Self {
                direction: self.direction,
                ..Self::default()
            }
    }
    /// Literal text, letters folded as the search over stored content does.
    fn pattern(&self) -> Result<Option<Regex>> {
        self.text
            .as_ref()
            .map(|text| {
                RegexBuilder::new(&regex::escape(text))
                    .case_insensitive(true)
                    .build()
                    .map_err(|error| Error::bad(format!("q cannot be searched for: {error}")))
            })
            .transpose()
    }
}

/// A message whose last part the scan has not come to yet.
#[derive(Clone, Debug)]
struct Open {
    position: u64,
    number: u64,
    opcode: u8,
    time_ns: u64,
    length: u64,
    /// The end of what was read of it, where a match may begin that the next
    /// part completes.
    tail: Vec<u8>,
    found: bool,
    /// Some of its bytes are not stored.
    holed: bool,
}

#[derive(Clone, Debug, Default)]
struct Scan {
    /// Parts read, and what they were.
    parts: usize,
    read: u64,
    matches: Vec<u64>,
    open: [Option<Open>; 2],
    /// Messages the filter cannot be answered for, since they are not stored.
    unjudged: u64,
    /// A segment was not in the store and may still come, so the next call
    /// starts over.
    unsettled: bool,
}

/// The matches so far.
pub(crate) struct Found {
    pub(crate) matches: Vec<u64>,
    pub(crate) unjudged: u64,
    /// The whole log was searched.
    pub(crate) complete: bool,
    /// Messages the search has passed.
    pub(crate) searched: u64,
}

fn identity(parts: &[Part]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in parts {
        (part.index, part.artifact, part.sha256, &part.lost).hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Default)]
pub(crate) struct Scans(Mutex<Vec<(String, Scan)>>);

impl Scans {
    /// The matches of `filter` in `log`, searched until `deadline`. `store`
    /// names the index the parts are from.
    pub(crate) fn find(
        &self,
        store: &str,
        log: &mut Log<'_>,
        filter: &Filter,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<Found> {
        let key = format!("{store}:{:?}:{filter:?}", log.connection.key);
        let held = {
            let mut scans = self.0.lock().unwrap_or_else(|held| held.into_inner());
            let at = scans.iter().position(|(held, _)| *held == key);
            at.map(|at| scans.remove(at).1)
        };
        // A segment the receiver refused since, or another store: search anew.
        let mut scan = held
            .filter(|scan| {
                scan.parts <= log.parts.len() && scan.read == identity(&log.parts[..scan.parts])
            })
            .unwrap_or_default();
        let pattern = filter.pattern()?;
        let ran = scan.run(log, filter, pattern.as_ref(), deadline, cancelled);
        scan.read = identity(&log.parts[..scan.parts]);
        let found = Found {
            complete: scan.parts == log.parts.len(),
            searched: log.parts[..scan.parts]
                .last()
                .map_or(0, |part| part.position() + part.started()),
            ..scan.so_far(filter)
        };
        if !scan.unsettled {
            let mut scans = self.0.lock().unwrap_or_else(|held| held.into_inner());
            scans.insert(0, (key, scan));
            scans.truncate(KEPT);
        }
        ran.map(|()| found)
    }
}

impl Scan {
    fn run(
        &mut self,
        log: &mut Log<'_>,
        filter: &Filter,
        pattern: Option<&Regex>,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        while self.parts < log.parts.len() {
            check_cancelled(cancelled, WHAT)?;
            let at = self.parts;
            if self.skips(&log.parts, at, filter) {
                self.parts += 1;
                continue;
            }
            // The first part of a call is always read, so every call goes on.
            let part = log.parts[at].clone();
            match log.open(at)? {
                Err(reason) => {
                    // The receiver may not have confirmed it yet.
                    self.unsettled |= reason == NOT_IN_STORE;
                    self.lost(&part, filter);
                }
                Ok(bytes) => self.stored(&part, bytes, filter, pattern),
            }
            self.parts += 1;
            if Instant::now() >= deadline {
                break;
            }
        }
        Ok(())
    }

    /// Whether a part can hold no match, by its record alone.
    fn skips(&self, parts: &[Part], at: usize, filter: &Filter) -> bool {
        let part = &parts[at];
        if part.lost.is_some() || self.open.iter().any(Option::is_some) {
            return false;
        }
        let next = parts.get(at + 1).and_then(|next| next.first_ns);
        let before = filter
            .from_ns
            .is_some_and(|from| next.is_some_and(|next| next < from));
        let after = filter
            .to_ns
            .is_some_and(|to| part.first_ns.is_some_and(|first| first > to));
        let whole = part.ranges.iter().all(|r| r.started == r.finished);
        let small = filter
            .min_size
            .is_some_and(|size| part.ranges.iter().all(|r| r.bytes < size));
        // A message that goes on into the next part is followed there.
        whole && (before || after || small || part.started() == 0)
    }

    fn push(&mut self, position: u64) {
        // A long message ends after shorter ones that started later.
        let at = self.matches.partition_point(|held| *held < position);
        self.matches.insert(at, position);
    }

    fn judge(&mut self, direction: usize, message: &Open, filter: &Filter) {
        match verdict(direction, message, filter) {
            Some(true) => self.push(message.position),
            Some(false) => {}
            None => self.unjudged += 1,
        }
    }

    /// A part that is not stored: a message that ran into it has a hole, and
    /// those that began in it are not there.
    fn lost(&mut self, part: &Part, filter: &Filter) {
        for (direction, range) in part.ranges.iter().enumerate() {
            let Some(mut open) = self.open[direction].take() else {
                continue;
            };
            open.length = open.length.saturating_add(range.bytes);
            open.holed = true;
            if range.started > 0 || range.finished > 0 {
                self.judge(direction, &open, filter);
            } else {
                self.open[direction] = Some(open);
            }
        }
        self.missing(part, [0; 2], filter);
    }

    /// The messages a part should hold after the `found` ones and does not.
    fn missing(&mut self, part: &Part, found: [u64; 2], filter: &Filter) {
        let rest = [0, 1].map(|d| part.ranges[d].started.saturating_sub(found[d]));
        if !filter.knows_lost() {
            self.unjudged += rest[0] + rest[1];
            return;
        }
        let first = part.position() + found[0] + found[1];
        for (direction, from) in [(0, first), (1, first + rest[0])] {
            if filter.direction.is_none_or(|wanted| wanted == direction) {
                self.matches.extend(from..from + rest[direction]);
            }
        }
    }

    fn stored(&mut self, part: &Part, bytes: &[u8], filter: &Filter, pattern: Option<&Regex>) {
        let mut found = [0u64; 2];
        let overlap = filter.text.as_ref().map_or(0, |text| text.len() * 4);
        for entry in Entries::new(bytes).filter(|entry| entry.kind == MESSAGE) {
            let direction = entry.direction;
            if entry.first() {
                if let Some(open) = self.open[direction].take() {
                    self.judge(direction, &open, filter);
                }
                self.open[direction] = Some(Open {
                    position: part.position() + found[0] + found[1],
                    number: entry.message,
                    opcode: entry.opcode,
                    time_ns: entry.time_ns,
                    length: 0,
                    tail: Vec::new(),
                    found: pattern.is_none(),
                    holed: false,
                });
                found[direction] += 1;
            }
            let Some(open) = &mut self.open[direction] else {
                continue;
            };
            if open.number != entry.message {
                continue;
            }
            open.length = open.length.saturating_add(entry.length);
            let held = entry.bytes(bytes);
            open.holed |= (held.len() as u64) < entry.length;
            if let Some(pattern) = pattern.filter(|_| !open.found) {
                // A match may begin in the last part and end in this one.
                open.tail
                    .extend_from_slice(&held[..held.len().min(overlap)]);
                open.found = pattern.is_match(&open.tail) || pattern.is_match(held);
                if held.len() < overlap {
                    let past = open.tail.len().saturating_sub(overlap);
                    open.tail.drain(..past);
                } else {
                    open.tail = held[held.len() - overlap..].to_vec();
                }
            }
            if entry.last() {
                let open = self.open[direction].take().expect("just read");
                self.judge(direction, &open, filter);
            }
        }
        if part.cut {
            for open in self.open.iter_mut().flatten() {
                open.holed = true;
            }
        }
        self.missing(part, found, filter);
    }

    /// The matches with what the messages still going on say so far.
    fn so_far(&self, filter: &Filter) -> Found {
        let mut now = Scan {
            matches: self.matches.clone(),
            unjudged: self.unjudged,
            ..Self::default()
        };
        for (direction, open) in self.open.iter().enumerate() {
            if let Some(open) = open {
                now.judge(direction, open, filter);
            }
        }
        Found {
            matches: now.matches,
            unjudged: now.unjudged,
            complete: false,
            searched: 0,
        }
    }
}

/// Whether a message matches, or None when what is missing of it would say.
fn verdict(direction: usize, message: &Open, filter: &Filter) -> Option<bool> {
    if filter.direction.is_some_and(|wanted| wanted != direction)
        || filter.opcode.is_some_and(|wanted| wanted != message.opcode)
        || filter.from_ns.is_some_and(|from| message.time_ns < from)
        || filter.to_ns.is_some_and(|to| message.time_ns > to)
        || filter.max_size.is_some_and(|most| message.length > most)
    {
        return Some(false);
    }
    if (filter.min_size.is_some_and(|least| message.length < least) || !message.found)
        && message.holed
    {
        return None;
    }
    Some(message.found && filter.min_size.is_none_or(|least| message.length >= least))
}
