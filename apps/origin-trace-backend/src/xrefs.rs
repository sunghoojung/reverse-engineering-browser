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
//! requests is one small cursor entry for the current selection, so scrolling
//! seeks close to a page instead of rereading the whole store.
use crate::{
    error::Result,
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
use coverage::{coverage_document, gaps_for};
use plan::{Plan, build_plan, parse_event, static_rows};
pub use query::{VmHandlerInput, XrefQuery, vm_handler_input};
use row::Row;

pub const DEFAULT_LIMIT: usize = 128;
pub const MAX_LIMIT: usize = 512;
/// One cursor per this many matching rows and direction. A hundred million
/// links stay under a megabyte of anchors.
const ANCHOR_EVERY: u64 = 2048;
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
    last_anchor: u64,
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
            last_anchor: 0,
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
    fn full(&self) -> bool {
        self.wanted && self.rows.len() >= self.limit
    }
}

#[derive(Clone, Copy, Default)]
struct Anchor {
    position: u64,
    total: u64,
    matching: u64,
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

/// The current selection's cursors, shared by the pages of one list.
pub struct Entry {
    key: String,
    snapshot: u64,
    plan: Arc<Plan>,
    counts: [(u64, u64); 2],
    static_counts: [(u64, u64); 2],
    anchors: [Vec<Anchor>; 2],
    gaps: [Vec<Value>; 2],
    coverage: Value,
    link_parents: Arc<HashSet<(u64, u64)>>,
}

/// One entry: selections replace it, so a closed dock or a new session leaves
/// nothing behind beyond this.
#[derive(Default)]
pub struct Cursors(Mutex<Option<Arc<Entry>>>);

impl Cursors {
    fn current(&self, key: &str, snapshot: Option<u64>) -> Option<Arc<Entry>> {
        let entry = self.0.lock().ok()?.clone()?;
        (entry.key == key && snapshot.is_none_or(|snapshot| snapshot == entry.snapshot))
            .then_some(entry)
    }
    fn store(&self, entry: Arc<Entry>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(entry);
        }
    }
}

fn anchor_positions(sinks: &[Sink; 2], position: u64, anchors: &mut [Vec<Anchor>; 2]) {
    for (index, sink) in sinks.iter().enumerate() {
        if sink.matching >= sink.last_anchor + ANCHOR_EVERY
            || (sink.matching > 0 && anchors[index].is_empty())
        {
            let anchor = Anchor {
                position,
                total: sink.total,
                matching: sink.matching,
            };
            anchors[index].push(anchor);
        }
    }
}

/// Serves a page. A new selection is scanned from the start of the store; a
/// page of the selection already held resumes from its nearest cursor.
pub fn run(
    query: &XrefQuery,
    stores: &Stores,
    cursors: &Cursors,
    handler: Option<VmHandlerInput>,
    cancel: &AtomicBool,
) -> Result<Value> {
    let reader = Reader {
        cancel,
        deadline: Instant::now() + SCAN_DEADLINE,
        cancelled: "The cross-reference request was cancelled",
    };
    let end = complete_end(&stores.events)?;
    let snapshot = query.snapshot.map_or(end, |value| value.min(end));
    let key = query.cache_key();
    let entry = cursors.current(&key, query.snapshot);
    let entry = match entry {
        Some(entry) => entry,
        None => {
            let plan = Arc::new(build_plan(query, stores, &reader, snapshot, handler)?);
            let entry = full_pass(query, stores, plan, snapshot, &reader)?;
            cursors.store(entry.clone());
            return Ok(document(query, &entry, snapshot));
        }
    };
    let window = window_pass(query, stores, &entry, snapshot, &reader)?;
    let mut value = document(query, &entry, snapshot);
    for (direction, rows) in window {
        value["pages"][direction.key()]["rows"] = Value::Array(rows);
    }
    Ok(value)
}

fn full_pass(
    query: &XrefQuery,
    stores: &Stores,
    plan: Arc<Plan>,
    snapshot: u64,
    reader: &Reader<'_>,
) -> Result<Arc<Entry>> {
    let needle = query.filter.as_str();
    let wants = |direction: Direction| query.directions.contains(&direction);
    let mut sinks = [
        Sink::new(wants(Direction::In), query.offset, query.limit),
        Sink::new(wants(Direction::Out), query.offset, query.limit),
    ];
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
    let static_counts = [
        (sinks[0].total, sinks[0].matching),
        (sinks[1].total, sinks[1].matching),
    ];
    let mut anchors = [Vec::new(), Vec::new()];
    if !matches!(plan.as_ref(), Plan::Unresolved { .. }) {
        let prefilter = plan_filter(&plan);
        let scanned = reader.lines(
            &stores.events,
            0,
            snapshot,
            prefilter,
            &mut |position, record| {
                let mut event = parse_event(record)?;
                anchor_positions(&sinks, position, &mut anchors);
                for sink in &mut sinks {
                    if sink.matching >= sink.last_anchor + ANCHOR_EVERY {
                        sink.last_anchor = sink.matching;
                    }
                }
                classify_event(&plan, &mut event, &mut facts, &mut sinks, needle);
                Some(true)
            },
        )?;
        facts.scanned_end = scanned.position;
        facts.stopped_deadline = scanned.stopped == Stopped::Deadline;
        facts.malformed = scanned.malformed;
    }
    let gaps = gaps_for(&plan, &facts);
    let coverage = coverage_document(
        &facts,
        snapshot,
        matches!(plan.as_ref(), Plan::Unresolved { .. }),
    );
    let counts = [
        (sinks[0].total, sinks[0].matching),
        (sinks[1].total, sinks[1].matching),
    ];
    let link_parents = Arc::new(std::mem::take(&mut facts.link_parents));
    let [in_rows, out_rows] = sinks;
    let entry = Arc::new(Entry {
        key: query.cache_key(),
        snapshot,
        plan,
        counts,
        static_counts,
        anchors,
        gaps,
        coverage,
        link_parents,
    });
    FIRST_PAGE.with(|slot| {
        *slot.borrow_mut() = Some([in_rows.rows, out_rows.rows]);
    });
    Ok(entry)
}

// The first pass already built the first page; carrying it through a thread
// local keeps `Entry` free of rows, so nothing else can retain them.
thread_local! {
    static FIRST_PAGE: std::cell::RefCell<Option<[Vec<Value>; 2]>> = const { std::cell::RefCell::new(None) };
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

/// One page of a selection whose totals are already known. The nearest cursor
/// is the only reason this does not read the store from the start.
fn window_pass(
    query: &XrefQuery,
    stores: &Stores,
    entry: &Entry,
    snapshot: u64,
    reader: &Reader<'_>,
) -> Result<Vec<(Direction, Vec<Value>)>> {
    let needle = query.filter.as_str();
    let mut result = Vec::new();
    for direction in &query.directions {
        let index = direction.index();
        let (static_total, static_matching) = entry.static_counts[index];
        let mut sinks = [Sink::new(false, 0, 0), Sink::new(false, 0, 0)];
        sinks[index] = Sink::new(true, query.offset, query.limit);
        let plan = &entry.plan;
        if query.offset < static_matching {
            static_rows(plan, stores, &mut sinks, needle);
        } else {
            sinks[index].total = static_total;
            sinks[index].matching = static_matching;
        }
        let mut start = 0;
        if query.offset >= static_matching
            && let Some(anchor) = entry.anchors[index]
                .iter()
                .rev()
                .find(|anchor| anchor.matching <= query.offset)
        {
            start = anchor.position;
            sinks[index].total = anchor.total;
            sinks[index].matching = anchor.matching;
        }
        if !sinks[index].full() && !matches!(plan.as_ref(), Plan::Unresolved { .. }) {
            let mut facts = PassFacts {
                link_parents: (*entry.link_parents).clone(),
                ..PassFacts::default()
            };
            reader.lines(
                &stores.events,
                start,
                snapshot,
                plan_filter(plan),
                &mut |_, record| {
                    let mut event = parse_event(record)?;
                    classify_event(plan, &mut event, &mut facts, &mut sinks, needle);
                    Some(!sinks[index].full())
                },
            )?;
        }
        result.push((*direction, std::mem::take(&mut sinks[index].rows)));
    }
    Ok(result)
}

fn document(query: &XrefQuery, entry: &Entry, snapshot: u64) -> Value {
    let first = FIRST_PAGE.with(|slot| slot.borrow_mut().take());
    let mut pages = serde_json::Map::new();
    for direction in Direction::ALL {
        if !query.directions.contains(&direction) {
            continue;
        }
        let rows = first
            .as_ref()
            .map(|pages| pages[direction.index()].clone())
            .unwrap_or_default();
        pages.insert(
            direction.key().to_owned(),
            json!({
                "offset": query.offset,
                "limit": query.limit,
                "returned": rows.len(),
                "rows": rows,
            }),
        );
    }
    let [(in_total, in_matching), (out_total, out_matching)] = entry.counts;
    json!({
        "contract_version": 1,
        "document_kind": "reb-xrefs",
        "selection": entry.plan.selection(),
        "filter": query.filter,
        "snapshot": snapshot.to_string(),
        "counts": {
            "in": {"total": in_total, "matching": in_matching},
            "out": {"total": out_total, "matching": out_matching},
        },
        "pages": pages,
        "gaps": {
            "in": entry.gaps[0],
            "out": entry.gaps[1],
        },
        "coverage": entry.coverage,
    })
}
