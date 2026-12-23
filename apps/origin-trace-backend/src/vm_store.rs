//! The event store as the VM analysis reads it: streamed line by line up to
//! the length it had when the read began, each record folded into what the
//! documents need of it and then let go. Repeats and conflicts are told by
//! identity alone: a set of the identities read says that a line repeats one,
//! and only then is the store read again to compare the two.
//!
//! A `Store` can go on from where it stopped. A record store only grows, so
//! the next analysis folds the records appended since and no others.
use super::{
    Runtime,
    identity::{IdSet, Identity, id, identity},
    input::{Cursor, Lines, Omissions},
    progress::{Phase, Progress},
};
use crate::{
    error::Result,
    evidence,
    file_stamp::Stamp,
    js_dispatch_quiet,
    vm_host_links::{self, Host},
    vm_opcode::{Again, Facts},
    vm_request_links,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::LazyLock,
};

/// The longest event line the analysis reads, as the profile names it, so a
/// line too long to be a record costs one bounded read.
static EVENT_LINE_BYTES: LazyLock<usize> =
    LazyLock::new(|| super::CONFIG["MAX_EVENT_LINE_BYTES"].as_u64().unwrap() as usize);

/// Bytes before the point a read stopped at that must be unchanged for the
/// next one to go on from there.
const ANCHOR: u64 = 64;

/// Where a read stopped: the end of the last whole line.
struct Stopped {
    cursor: Cursor,
    /// The store's length and stamp when the read began.
    stamp: Stamp,
    anchor: Vec<u8>,
    /// A last line without its newline was read as a record, so the rest of
    /// it, once written, could not be taken back.
    unfinished: bool,
}

/// The digests of the armed dispatch sites, which decide the compile records
/// a read keeps.
type Armed = Vec<(usize, Vec<js_dispatch_quiet::Sha>)>;

fn armed_digests(armed: Option<&js_dispatch_quiet::Armed>) -> Armed {
    armed
        .into_iter()
        .flat_map(|armed| &armed.sites)
        .map(|site| (site.slot, site.digests.iter().copied().collect()))
        .collect()
}

/// A line that repeats an identity whose first line has not been compared.
struct Repeat {
    identity: Identity,
    line: u64,
}

/// What the read made of the store so far.
#[derive(Default)]
pub(super) struct Store {
    pub facts: Facts,
    pub runtime: Runtime,
    /// Host events whose direct parent is a VM record, in store order.
    pub hosts: Vec<Host>,
    /// The records an exact request link follows.
    pub links: vm_request_links::Index,
    pub omissions: Omissions,
    pub gaps: u64,
    /// The session of every record, none for a record that names none.
    pub sessions: HashSet<Option<String>>,
    /// What says whether an armed dispatch site stayed quiet.
    pub quiet: js_dispatch_quiet::Seen,
    pub digest: String,
    pub length: u64,
    /// Every identity read, and those of VM records, which are the parents a
    /// positioned host event names.
    read: IdSet,
    vm: IdSet,
    /// The hash of the first line of each identity that has several.
    firsts: HashMap<Identity, u64>,
    /// Identities two different lines have. Neither is evidence.
    conflicts: HashSet<Identity>,
    armed: Armed,
    stopped: Option<Stopped>,
}

/// The identity of a contract-valid record the analysis can read.
fn contract(event: &Value) -> Option<Identity> {
    if event["type"] == "vm_dispatch_report" {
        crate::vm_dispatch_input::report_reference(event)?;
    }
    (matches!(event["protocol_version"].as_u64(), Some(2 | 3))
        && ["navigation_id", "frame_id"]
            .iter()
            .all(|key| id(&event[key]).is_some())
        && ["category", "type"]
            .iter()
            .all(|key| event[key].is_string())
        && !["artifact_id", "request_id"]
            .iter()
            .any(|key| event.get(key).is_some_and(|value| id(value).is_none())))
    .then(|| identity(event))
    .flatten()
}

fn line_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn is_gap(event: &Value) -> bool {
    event["type"] == "gap"
}

/// The parent a host event names, whatever way its number is written.
fn parent(event: &Value, (session, process, _): Identity) -> Option<Identity> {
    let parent = event["parent_event_id"].as_str()?.parse().ok()?;
    Some((session, process, parent))
}

impl Store {
    /// The store at `path` as it is now: `previous` with the records appended
    /// since, or all of it when `previous` is of another store.
    pub(super) fn read(
        previous: Option<Self>,
        path: &Path,
        armed: Option<&js_dispatch_quiet::Armed>,
        progress: &Progress,
    ) -> Result<Self> {
        let file = match evidence::regular_file(path) {
            Ok(file) => Some(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let digests = armed_digests(armed);
        let Some(mut file) = file else {
            return Ok(Self {
                digest: super::input::digest_of_nothing(),
                ..Self::default()
            });
        };
        let stamp = Stamp::of(&file.metadata()?);
        progress.start(Phase::Events, stamp.bytes);
        let mut store = match previous {
            Some(store) if store.armed == digests && store.goes_on(&mut file, stamp)? => store,
            _ => Self {
                armed: digests,
                ..Self::default()
            },
        };
        let repeats = store.fold_from(path, armed, stamp, progress)?;
        if store.compare(path, stamp.bytes, repeats, progress)? {
            // A record folded before its conflict arrived is taken back out
            // by folding the store again without it.
            store = Self {
                armed: store.armed,
                firsts: store.firsts,
                conflicts: store.conflicts,
                ..Self::default()
            };
            progress.start(Phase::ConflictingEvents, stamp.bytes);
            store.fold_from(path, armed, stamp, progress)?;
        }
        Ok(store)
    }

    /// Whether the open store is the one this read stopped in, only grown. A
    /// store that shrank, was replaced, was cleared and written again or was
    /// changed in place is not. Only Unix names a file and its change time.
    fn goes_on(&self, file: &mut File, stamp: Stamp) -> Result<bool> {
        let Some(stopped) = &self.stopped else {
            return Ok(false);
        };
        Ok(cfg!(unix)
            && !stopped.unfinished
            && stopped.stamp.inode == stamp.inode
            && stamp.bytes >= stopped.stamp.bytes
            && !stopped.stamp.changed_in_place(file, stamp)?
            && anchor(file, stopped.cursor.offset)? == stopped.anchor)
    }

    /// Folds the lines from where the read stopped up to the length `stamp`
    /// has. Returns the lines that repeat an identity not compared yet.
    fn fold_from(
        &mut self,
        path: &Path,
        armed: Option<&js_dispatch_quiet::Armed>,
        stamp: Stamp,
        progress: &Progress,
    ) -> Result<Vec<Repeat>> {
        let cursor = self.stopped.take().map(|stopped| stopped.cursor);
        let file = evidence::regular_file(path)?;
        let mut lines = Lines::hashed(
            file,
            cursor.unwrap_or_default(),
            *EVENT_LINE_BYTES,
            stamp.bytes,
        )?;
        let mut repeats = Vec::new();
        while let Some(line) = lines.next()? {
            progress.reach(line.end)?;
            let Some(bytes) = line.bytes else {
                self.omissions
                    .add("event-line-byte-limit", Some(line.number));
                continue;
            };
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Ok(event) = serde_json::from_slice::<Value>(bytes) else {
                self.omissions.add("malformed-event", Some(line.number));
                continue;
            };
            self.fold(&event, bytes, line.number, armed, &mut repeats);
        }
        let (digest, cursor, unfinished) = lines.finish();
        self.digest = digest;
        self.length = stamp.bytes;
        self.stopped = Some(Stopped {
            anchor: anchor(&mut evidence::regular_file(path)?, cursor.offset)?,
            cursor,
            stamp,
            unfinished,
        });
        Ok(repeats)
    }

    fn fold(
        &mut self,
        event: &Value,
        bytes: &[u8],
        line: u64,
        armed: Option<&js_dispatch_quiet::Armed>,
        repeats: &mut Vec<Repeat>,
    ) {
        let session = event["session_id"].as_str();
        if !self
            .sessions
            .iter()
            .any(|known| known.as_deref() == session)
        {
            self.sessions.insert(session.map(str::to_owned));
        }
        let Some(key) = contract(event) else {
            self.omissions.add("invalid-event-contract", Some(line));
            return;
        };
        if let Some(armed) = armed
            && let Some(fact) = js_dispatch_quiet::fact(event)
        {
            match fact {
                // Only the compiles of armed texts are kept: a session has
                // tens of thousands of others.
                js_dispatch_quiet::Fact::Compiled { digest, .. } if !armed.wants(&digest) => {}
                fact => self.quiet.add(fact),
            }
        }
        // Transport gap markers reuse the preceding retained event's
        // sequence. They are coverage evidence, not conflicting events.
        if is_gap(event) {
            self.gaps += 1;
            self.facts.gap(event);
            return;
        }
        let vm = event["category"] == "vm";
        let host = vm_host_links::host_event(event);
        let capture = event["category"] == "artifact" && event["type"] == "artifact_captured";
        if !vm && !capture && !Runtime::reads(event) {
            return;
        }
        if !self.read.insert(key) {
            match self.firsts.get(&key) {
                Some(first) if *first == line_hash(bytes) => (),
                Some(_) if self.conflicts.contains(&key) => {
                    self.omissions.add("conflicting-event-identity", Some(line));
                }
                _ => repeats.push(Repeat {
                    identity: key,
                    line,
                }),
            }
            return;
        }
        let positioned = host
            && event["artifact_id"].as_str().is_some_and(|id| id != "0")
            && parent(event, key).is_some_and(|parent| self.vm.contains(parent));
        if vm {
            self.vm.insert(key);
        }
        if self.conflicts.contains(&key) {
            return;
        }
        if vm || capture || positioned {
            self.facts.fold(event, key, line);
        }
        if positioned {
            self.hosts.extend(Host::of(event));
        }
        self.links.add(event);
        self.runtime.fold(event);
    }

    /// Compares each repeated line with the first line of its identity.
    /// Identical redelivery is idempotent; a different line makes both no
    /// evidence. Answers whether a line folded as evidence turned out so.
    fn compare(
        &mut self,
        path: &Path,
        length: u64,
        repeats: Vec<Repeat>,
        progress: &Progress,
    ) -> Result<bool> {
        if repeats.is_empty() {
            return Ok(false);
        }
        progress.start(Phase::ConflictingEvents, length);
        // The lines each identity has, first line first, in one more pass.
        let wanted = repeats
            .iter()
            .map(|repeat| repeat.identity)
            .collect::<HashSet<_>>();
        let last = repeats.iter().map(|repeat| repeat.line).max().unwrap_or(0);
        let mut found = false;
        let mut lines = Lines::new(evidence::regular_file(path)?, *EVENT_LINE_BYTES, length);
        while let Some(line) = lines.next()? {
            if line.number > last {
                break;
            }
            progress.reach(line.end)?;
            let Some((bytes, event)) = line
                .bytes
                .and_then(|bytes| Some((bytes, serde_json::from_slice::<Value>(bytes).ok()?)))
            else {
                continue;
            };
            let Some(key) = contract(&event).filter(|key| wanted.contains(key)) else {
                continue;
            };
            if is_gap(&event) || !reads(&event) {
                continue;
            }
            let hash = line_hash(bytes);
            if *self.firsts.entry(key).or_insert(hash) != hash {
                found |= self.conflicts.insert(key);
            }
        }
        Ok(found)
    }

    /// Runs `answer` with a way to read the folded records once more.
    pub(super) fn again<T>(&self, path: &Path, answer: impl FnOnce(&Again<'_>) -> T) -> T {
        let length = self.length;
        let conflicts = &self.conflicts;
        answer(&Again::new(&|visit| {
            let mut seen = IdSet::default();
            let mut lines = Lines::new(evidence::regular_file(path)?, *EVENT_LINE_BYTES, length);
            while let Some(line) = lines.next()? {
                let Some(event) = line
                    .bytes
                    .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                else {
                    continue;
                };
                if event["category"] == "vm"
                    && !is_gap(&event)
                    && let Some(key) = contract(&event)
                    && seen.insert(key)
                    && !conflicts.contains(&key)
                    && !visit(&event, line.number)
                {
                    break;
                }
            }
            Ok(())
        }))
    }
}

/// Whether the analysis reads a record at all.
fn reads(event: &Value) -> bool {
    event["category"] == "vm"
        || (event["category"] == "artifact" && event["type"] == "artifact_captured")
        || Runtime::reads(event)
}

/// The bytes just before `offset`, which change when the store is cleared and
/// written again past it.
fn anchor(file: &mut File, offset: u64) -> Result<Vec<u8>> {
    let start = offset.saturating_sub(ANCHOR);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(offset - start).read_to_end(&mut bytes)?;
    Ok(bytes)
}
