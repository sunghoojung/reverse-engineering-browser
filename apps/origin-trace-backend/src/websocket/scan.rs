//! Which messages of a connection match a filter. A scan reads the log's
//! segments in order, keeps the positions it found, and goes on from there on
//! the next call, so a page of a filtered list never starts over and a list
//! of an open connection grows with it.
use super::{
    log::{self, Missing},
    positions::Positions,
    read::{Log, NOT_IN_STORE, WHAT},
    store::Part,
};
use crate::error::{Error, Result, check_cancelled};
use regex::bytes::{Regex, RegexBuilder};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::atomic::AtomicBool,
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

/// Scans kept between calls, the ones read last. Matches that follow each other
/// are one run of 16 bytes, so a million that stand alone cost 16 MB.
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
    matches: Arc<Positions>,
    open: [Option<Open>; 2],
    /// Messages the filter cannot be answered for, since they are not stored.
    unjudged: u64,
    waiting: Option<Waiting>,
}

/// Segments the store did not have yet when the scan passed them, and the scan
/// as it was before the first of them. It goes on without them, and from there
/// again once one of them has come.
#[derive(Clone, Debug)]
struct Waiting {
    parts: Vec<usize>,
    before: Arc<Scan>,
}

/// The matches so far.
pub(crate) struct Found {
    pub(crate) matches: Arc<Positions>,
    pub(crate) unjudged: u64,
    /// The whole log was searched.
    pub(crate) complete: bool,
    /// Messages and segments the search has passed.
    pub(crate) searched: u64,
    pub(crate) segments: usize,
    /// How many matches stand before the first message that can still become
    /// one or change: it has not ended, or its segment is not there yet.
    pub(crate) settled: u64,
}

fn identity(parts: &[Part]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in parts {
        (part.index, part.artifact, part.sha256, &part.lost).hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Default)]
pub(crate) struct Scans(Mutex<Vec<(String, Arc<Scan>)>>);

impl Scans {
    fn held(&self) -> MutexGuard<'_, Vec<(String, Arc<Scan>)>> {
        self.0.lock().unwrap_or_else(|held| held.into_inner())
    }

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
        let held = self.held().iter().find(|scan| scan.0 == key).cloned();
        let held = held.map(|(_, scan)| scan);
        let mut scan = match &held {
            Some(scan) => scan.resumed(log)?,
            None => Arc::default(),
        };
        let mut ran = Ok(());
        if scan.parts < log.parts.len() {
            let pattern = filter.pattern()?;
            let next = Arc::make_mut(&mut scan);
            ran = next.run(log, filter, pattern.as_ref(), deadline, cancelled);
            next.read = identity(&log.parts[..next.parts]);
        }
        let mut scans = self.held();
        // Another call may have gone further meanwhile. Its scan stays then.
        let now = scans.iter().position(|scan| scan.0 == key);
        let now = now.map(|at| scans.remove(at).1);
        let further = now.filter(|now| {
            now.parts > scan.parts && !held.is_some_and(|held| Arc::ptr_eq(&held, now))
        });
        scans.insert(0, (key, further.unwrap_or_else(|| scan.clone())));
        scans.truncate(KEPT);
        drop(scans);
        ran?;
        Ok(scan.so_far(filter, &log.parts))
    }
}

impl Scan {
    /// The scan to go on with in `log`: this one, the one before the first
    /// segment that has come since or was refused, or a new one for a log that
    /// is another by now.
    fn resumed(self: &Arc<Self>, log: &Log<'_>) -> Result<Arc<Self>> {
        let reads = |scan: &Arc<Self>| {
            let same =
                scan.parts <= log.parts.len() && scan.read == identity(&log.parts[..scan.parts]);
            same.then(|| scan.clone())
        };
        let Some(waiting) = &self.waiting else {
            return Ok(reads(self).unwrap_or_default());
        };
        Ok(match reads(self) {
            Some(scan) if !log.any_stored(&waiting.parts)? => scan,
            _ => reads(&waiting.before).unwrap_or_default(),
        })
    }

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
            let absent = matches!(log.open(at)?, Err(reason) if reason == NOT_IN_STORE);
            if absent {
                self.wait(&log.parts, at);
            }
            match log.open(at)? {
                Err(_) => self.lost(&part, filter),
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

    /// The receiver may not have confirmed part `at` yet.
    fn wait(&mut self, parts: &[Part], at: usize) {
        if let Some(waiting) = &mut self.waiting {
            waiting.parts.push(at);
            return;
        }
        let mut before = self.clone();
        before.read = identity(&parts[..at]);
        self.waiting = Some(Waiting {
            parts: vec![at],
            before: Arc::new(before),
        });
    }

    fn judge(&mut self, direction: usize, message: &Open, filter: &Filter) {
        match verdict(direction, message, filter) {
            Some(true) => {
                Arc::make_mut(&mut self.matches).add(message.position, message.position + 1)
            }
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
        self.missing(part, &Missing::after([0; 2], &part.ranges), filter);
    }

    /// Messages a part should hold and does not.
    fn missing(&mut self, part: &Part, missing: &Missing, filter: &Filter) {
        let [sent, received] = missing.counts;
        if !filter.knows_lost() {
            self.unjudged += sent + received;
            return;
        }
        let first = part.position() + missing.place;
        for (direction, from, count) in [(0, first, sent), (1, first + sent, received)] {
            if filter.direction.is_none_or(|wanted| wanted == direction) {
                Arc::make_mut(&mut self.matches).add(from, from + count);
            }
        }
    }

    fn stored(&mut self, part: &Part, bytes: &[u8], filter: &Filter, pattern: Option<&Regex>) {
        let overlap = filter.text.as_ref().map_or(0, |text| text.len() * 4);
        let mut entries = log::messages(bytes, part.ranges);
        for (entry, place) in entries.by_ref() {
            let direction = entry.direction;
            if let Some(open) = self.open[direction].as_mut().filter(|_| entry.broken) {
                open.holed = true;
                open.tail.clear();
            }
            if let Some(place) = place {
                if let Some(open) = self.open[direction].take() {
                    self.judge(direction, &open, filter);
                }
                self.open[direction] = Some(Open {
                    position: part.position() + place,
                    number: entry.message,
                    opcode: entry.opcode,
                    time_ns: entry.time_ns,
                    length: 0,
                    tail: Vec::new(),
                    found: pattern.is_none(),
                    holed: false,
                });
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
        for (direction, open) in self.open.iter_mut().enumerate() {
            if let Some(open) = open.as_mut().filter(|_| part.cut || entries.gap(direction)) {
                open.holed = true;
                open.tail.clear();
            }
        }
        for missing in entries.missing() {
            self.missing(part, &missing, filter);
        }
    }

    /// The matches with what the messages still going on say so far.
    fn so_far(&self, filter: &Filter, parts: &[Part]) -> Found {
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
        let wanted = |direction: &usize| filter.direction.is_none_or(|only| only == *direction);
        let going_on = |scan: &Self| {
            let open = [0, 1].into_iter().filter(wanted);
            open.filter_map(|direction| Some(scan.open[direction].as_ref()?.position))
                .min()
        };
        let waiting = self.waiting.as_ref();
        let late = waiting.map(|waiting| parts[waiting.parts[0]].position());
        let into_late = waiting.and_then(|waiting| going_on(&waiting.before));
        let unsettled = [going_on(self), late, into_late]
            .into_iter()
            .flatten()
            .min();
        Found {
            settled: unsettled.map_or(now.matches.len(), |place| now.matches.before(place)),
            matches: now.matches,
            unjudged: now.unjudged,
            complete: self.parts == parts.len(),
            searched: parts[..self.parts].last().map_or(0, Part::end),
            segments: self.parts,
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
