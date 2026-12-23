//! Cross-references for one selection: the evidence that points at it and the
//! evidence it points at. This is a projection over links the stores already
//! hold (parent events, request initiators and lifecycle, host links, artifact
//! creators, Wasm import/export uses and retained dispatch samples). A link
//! that was not recorded is a gap row, never an inferred caller.
//!
//! The event store is read forward once for each new selection, with a regular
//! expression over raw bytes so only candidate records are parsed. Rows outside
//! the requested window are counted and dropped, so a selection with a million
//! links costs the same memory as one with ten. The only state kept between
//! requests is one small cursor entry for the current selection: its totals and
//! where its rows are. A later page seeks close to its rows and stops once it
//! has them, in one read for both directions. The entry is of one length of the
//! store and of what else it was made from (`Basis`), so a store that grew, and
//! a manifest or a VM analysis that changed, is counted again.
use crate::{
    error::Result,
    file_stamp::Stamp,
    store_scan::{Reader, Stopped, Stores, complete_end},
};
use regex::bytes::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

mod classify;
mod coverage;
mod plan;
mod query;
mod row;
#[cfg(test)]
mod tests;
mod wasm;

use classify::classify_event;
use coverage::{SCAN_DEADLINE_REASON, coverage_document, gaps_for};
use plan::{Plan, build_plan, parse_event, static_rows};
pub use query::{VmHandlerInput, XrefQuery, vm_handler_input};
use row::Row;

pub const DEFAULT_LIMIT: usize = 128;
pub const MAX_LIMIT: usize = 512;
/// A new cursor after this many matching rows of a direction, or this many
/// bytes of the store. At 40 bytes each, the cursors of a hundred million links
/// take about 2 MB, and those of a terabyte of events 1.3 MB.
const ANCHOR_ROWS: u64 = 2048;
const ANCHOR_BYTES: u64 = 32 << 20;
/// A pathological store is reported as a visible cut rather than an endless
/// request. Reaching this is rare: the byte prefilter reads gigabytes in it.
const SCAN_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    In,
    Out,
}
impl Direction {
    const ALL: [Self; 2] = [Self::In, Self::Out];
    fn key(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
        }
    }
    fn index(self) -> usize {
        match self {
            Self::In => 0,
            Self::Out => 1,
        }
    }
}

struct Sink {
    offset: u64,
    limit: usize,
    total: u64,
    matching: u64,
    rows: Vec<Value>,
    wanted: bool,
}

impl Sink {
    fn new(wanted: bool, offset: u64, limit: usize) -> Self {
        Self {
            offset,
            limit,
            total: 0,
            matching: 0,
            rows: Vec::new(),
            wanted,
        }
    }
    fn push(&mut self, row: &Row<'_>, direction: Direction, needle: &str) {
        self.total += 1;
        if !row.matches(needle) {
            return;
        }
        if self.wanted && self.matching >= self.offset && self.rows.len() < self.limit {
            self.rows.push(row.json(direction));
        }
        self.matching += 1;
    }
    fn counted(&self) -> Counted {
        Counted {
            total: self.total,
            matching: self.matching,
        }
    }
}

/// The rows of one direction counted so far, and those the filter kept.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Counted {
    total: u64,
    matching: u64,
}

/// A record that adds a row, and what both directions had counted before it,
/// so one read from here can serve both.
struct Anchor {
    position: u64,
    before: [Counted; 2],
}

/// Counters of the first full pass, kept with the cursors.
#[derive(Default)]
struct PassFacts {
    saw_samples: bool,
    /// The session is a complete recording that armed no Wasm sampler.
    samples_recorded: bool,
    saw_gap_reasons: BTreeSet<String>,
    initiator_found: bool,
    /// A memory-cache reuse's named source request was found.
    source_found: bool,
    /// Why a request of the named ID is not the reuse's load, as the request
    /// index's `memory_cache_source.reason` says.
    source_mismatch: Option<&'static str>,
    parent_found: bool,
    link_parents: HashSet<(u64, u64)>,
    scanned_end: u64,
    stopped_deadline: bool,
    malformed: u64,
}

/// What a list is made from besides the event store.
#[derive(Default, PartialEq, Eq)]
struct Basis {
    /// The artifact manifest: links to and from artifacts, and their names.
    manifest: Option<Stamp>,
    /// The digest of the VM analysis a handler was looked up in. None until
    /// one is loaded.
    analysis: Option<String>,
}
impl Basis {
    fn of(query: &XrefQuery, stores: &Stores, handler: Option<&VmHandlerInput>) -> Self {
        Self {
            manifest: query
                .reads_manifest()
                .then(|| std::fs::metadata(stores.artifacts.join("manifest.jsonl")).ok())
                .flatten()
                .map(|metadata| Stamp::of(&metadata)),
            analysis: handler.and_then(|handler| handler.analysis.clone()),
        }
    }
}

/// The current selection's cursors, shared by the pages of one list.
pub struct Entry {
    key: String,
    snapshot: u64,
    basis: Basis,
    plan: Arc<Plan>,
    counts: [Counted; 2],
    static_counts: [Counted; 2],
    anchors: Vec<Anchor>,
    gaps: [Vec<Value>; 2],
    coverage: Value,
    /// Every record up to `snapshot` was read, so `counts` are the totals.
    counted_all: bool,
    link_parents: Arc<HashSet<(u64, u64)>>,
}

/// One entry: selections replace it, so a closed dock or a new session leaves
/// nothing behind beyond this.
#[derive(Default)]
pub struct Cursors(Mutex<Option<Arc<Entry>>>);

impl Cursors {
    /// The entry that can serve this page. A store that grew, or a basis that
    /// changed, has other totals and can hold what the selection lacked. A
    /// first page is also looked up again after a pass that was cut short or
    /// could not read a file, which may get further now; a later one goes on
    /// from there, or no pass would reach the end of a store that takes longer.
    /// A page that names its `snapshot` keeps to the list it was given with,
    /// unless nothing was found then and so there is no list to keep to.
    fn current(&self, query: &XrefQuery, snapshot: u64, basis: &Basis) -> Option<Arc<Entry>> {
        let entry = self.0.lock().ok()?.clone()?;
        let same_list = query.snapshot.is_some() && entry.plan.resolved();
        let whole = entry.counted_all && entry.plan.read_all();
        let same_answer = entry.basis == *basis && (whole || query.offset > 0);
        (entry.key == query.cache_key() && entry.snapshot == snapshot && (same_list || same_answer))
            .then_some(entry)
    }
    /// Forgets the selection, whose names and values are captured evidence.
    pub fn clear(&self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
    fn store(&self, entry: Arc<Entry>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(entry);
        }
    }
}

/// The rows of one page, by direction.
type Rows = [Vec<Value>; 2];

/// Serves a page. A new selection is scanned from the start of the store; a
/// page of the selection already held resumes from its nearest cursor.
pub fn run(
    query: &XrefQuery,
    stores: &Stores,
    cursors: &Cursors,
    handler: Option<VmHandlerInput>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let deadline = Instant::now() + SCAN_DEADLINE;
    run_until(deadline, query, stores, cursors, handler, cancel)
}

fn run_until(
    deadline: Instant,
    query: &XrefQuery,
    stores: &Stores,
    cursors: &Cursors,
    handler: Option<VmHandlerInput>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let reader = Reader {
        cancel,
        deadline,
        cancelled: "The cross-reference request was cancelled",
    };
    let end = complete_end(&stores.events)?;
    let snapshot = query.snapshot.map_or(end, |value| value.min(end));
    // Before anything is read, so a change meanwhile makes the entry another's.
    let basis = Basis::of(query, stores, handler.as_ref());
    if let Some(entry) = cursors.current(query, snapshot, &basis) {
        let (rows, stopped_at) = window_pass(query, stores, &entry, &reader)?;
        let mut document = document(query, &entry, rows);
        if let Some(position) = stopped_at {
            // The totals are known, but this page may lack rows.
            document["coverage"]["status"] = json!("partial");
            document["coverage"]["reason"] = json!(SCAN_DEADLINE_REASON);
            document["coverage"]["scanned_bytes"] = json!(position.to_string());
        }
        return Ok(document);
    }
    let plan = Arc::new(build_plan(query, stores, &reader, snapshot, handler)?);
    let (entry, rows) = full_pass(query, stores, plan, basis, snapshot, &reader)?;
    cursors.store(entry.clone());
    Ok(document(query, &entry, rows))
}

fn full_pass(
    query: &XrefQuery,
    stores: &Stores,
    plan: Arc<Plan>,
    basis: Basis,
    snapshot: u64,
    reader: &Reader<'_>,
) -> Result<(Arc<Entry>, Rows)> {
    let needle = query.filter.as_str();
    let mut sinks = query.sinks();
    let mut facts = PassFacts {
        samples_recorded: crate::session_completeness::files::samples_left_to_recording(
            &stores.events,
        ),
        ..PassFacts::default()
    };
    if let Plan::VmHandler { parents, .. } = plan.as_ref() {
        facts.link_parents = parents.clone();
    }
    static_rows(&plan, stores, &mut sinks, needle);
    let static_counts = sinks.each_ref().map(Sink::counted);
    let mut anchors = Vec::<Anchor>::new();
    if plan.resolved() {
        let scanned = reader.lines(
            &stores.events,
            0,
            snapshot,
            plan_filter(&plan),
            &mut |position, record| {
                let mut event = parse_event(record)?;
                let before = sinks.each_ref().map(Sink::counted);
                classify_event(&plan, &mut event, &mut facts, &mut sinks, needle);
                let added = (0..2).any(|index| sinks[index].matching > before[index].matching);
                if added
                    && anchors.last().is_none_or(|last| {
                        position >= last.position + ANCHOR_BYTES
                            || (0..2).any(|index| {
                                before[index].matching >= last.before[index].matching + ANCHOR_ROWS
                            })
                    })
                {
                    anchors.push(Anchor { position, before });
                }
                Some(true)
            },
        )?;
        facts.scanned_end = scanned.position;
        facts.stopped_deadline = scanned.stopped == Stopped::Deadline;
        facts.malformed = scanned.malformed;
    }
    let gaps = gaps_for(&plan, &facts);
    let coverage = coverage_document(&facts, snapshot, !plan.resolved());
    let entry = Arc::new(Entry {
        key: query.cache_key(),
        snapshot,
        basis,
        plan,
        counts: sinks.each_ref().map(Sink::counted),
        static_counts,
        anchors,
        gaps,
        coverage,
        counted_all: !facts.stopped_deadline,
        link_parents: Arc::new(facts.link_parents),
    });
    Ok((entry, sinks.map(|sink| sink.rows)))
}

fn plan_filter(plan: &Plan) -> Option<&Regex> {
    match plan {
        Plan::Unresolved { .. } => None,
        Plan::Request { prefilter, .. }
        | Plan::Api { prefilter, .. }
        | Plan::Artifact { prefilter, .. }
        | Plan::VmHandler { prefilter, .. } => Some(prefilter),
    }
}

/// One page of a selection whose totals are already known, in one read for all
/// of its directions. It starts at the nearest cursor before the first row any
/// of them still needs and stops when each has its rows: a page that is not full
/// has all there are. Also returns where the deadline stopped it, if it did.
fn window_pass(
    query: &XrefQuery,
    stores: &Stores,
    entry: &Entry,
    reader: &Reader<'_>,
) -> Result<(Rows, Option<u64>)> {
    let needle = query.filter.as_str();
    let plan = &entry.plan;
    let mut sinks = query.sinks();
    let expected = entry.counts.map(|counted| {
        if entry.counted_all {
            let left = counted.matching.saturating_sub(query.offset);
            query.limit.min(usize::try_from(left).unwrap_or(usize::MAX))
        } else {
            query.limit
        }
    });
    let found = |sinks: &[Sink; 2], index: usize| {
        !sinks[index].wanted || sinks[index].rows.len() >= expected[index]
    };
    if (0..2)
        .any(|index| !found(&sinks, index) && query.offset < entry.static_counts[index].matching)
    {
        static_rows(plan, stores, &mut sinks, needle);
    }
    for index in 0..2 {
        // A direction that has its rows would list them again.
        sinks[index].wanted = !found(&sinks, index);
    }
    let mut stopped_at = None;
    if sinks.iter().any(|sink| sink.wanted) && plan.resolved() {
        let anchor = entry.anchors.iter().rev().find(|anchor| {
            (0..2).all(|index| {
                let next = query.offset.max(entry.static_counts[index].matching);
                !sinks[index].wanted || anchor.before[index].matching <= next
            })
        });
        let counted = anchor.map_or(entry.static_counts, |anchor| anchor.before);
        for (sink, counted) in sinks.iter_mut().zip(counted) {
            sink.total = counted.total;
            sink.matching = counted.matching;
        }
        let mut facts = PassFacts {
            link_parents: (*entry.link_parents).clone(),
            ..PassFacts::default()
        };
        let scanned = reader.lines(
            &stores.events,
            anchor.map_or(0, |anchor| anchor.position),
            entry.snapshot,
            plan_filter(plan),
            &mut |_, record| {
                let mut event = parse_event(record)?;
                classify_event(plan, &mut event, &mut facts, &mut sinks, needle);
                Some(!(0..2).all(|index| found(&sinks, index)))
            },
        )?;
        stopped_at = (scanned.stopped == Stopped::Deadline).then_some(scanned.position);
    }
    Ok((sinks.map(|sink| sink.rows), stopped_at))
}

fn document(query: &XrefQuery, entry: &Entry, rows: Rows) -> Value {
    let mut pages = serde_json::Map::new();
    for (direction, rows) in Direction::ALL.into_iter().zip(rows) {
        if !query.directions.contains(&direction) {
            continue;
        }
        let next = query.offset + rows.len() as u64;
        // A full page of a list the deadline left uncounted can have more.
        let more = entry.counts[direction.index()].matching > next
            || (!entry.counted_all && rows.len() == query.limit);
        pages.insert(
            direction.key().to_owned(),
            json!({
                "offset": query.offset,
                "limit": query.limit,
                "returned": rows.len(),
                "next_offset": more.then_some(next),
                "rows": rows,
            }),
        );
    }
    let counts = |index: usize| {
        let Counted { total, matching } = entry.counts[index];
        json!({"total": total, "matching": matching})
    };
    json!({
        "contract_version": 1,
        "document_kind": "reb-xrefs",
        "selection": entry.plan.selection(),
        "filter": query.filter,
        "snapshot": entry.snapshot.to_string(),
        "counts": {"in": counts(0), "out": counts(1)},
        "pages": pages,
        "gaps": {
            "in": entry.gaps[0],
            "out": entry.gaps[1],
        },
        "coverage": entry.coverage,
    })
}
