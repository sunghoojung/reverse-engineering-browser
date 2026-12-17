//! The session's completeness verdict (session_completeness), fed from the
//! same index position the summary reads, so the two never disagree.
use super::{Stored, exclusion_class, exclusion_meaning};
use crate::{
    error::Result,
    event_index::{self, Ends, Indexes},
    index_db::Position,
    session_completeness::{self, Files, IndexState, Inputs, files},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

/// How long an answer spends reading the artifact manifest and the blobs'
/// sizes, and how long one that was asked to read every blob back spends. A
/// read that does not finish keeps its place for the next answer.
const SCAN: Duration = Duration::from_millis(300);
const VERIFY: Duration = Duration::from_secs(8);

/// What a capture exclusion class left out, in words.
fn label(class: u8) -> &'static str {
    match exclusion_class(class).map(|(name, _)| name) {
        Some(
            "extension_worker" | "devtools_load" | "service_worker_no_page" | "browser_prefetch",
        ) => "requests no tab caused",
        Some("memory_cache_reuse" | "non_ordinary_page_reuse") => "memory-cache reuses",
        Some("webui_renderer" | "webui_request") => "browser-internal pages",
        _ => "browser-internal requests",
    }
}

/// The session folder as the verdict reads it. Read before the event index is
/// locked, so a long read of the blobs holds nothing else up.
pub fn read_files(store: &Path, artifacts: &Path, verify: bool) -> Files {
    files::read(
        store,
        artifacts,
        verify,
        Instant::now() + if verify { VERIFY } else { SCAN },
    )
}

/// The verdict at the position the index stands at.
pub(super) fn assess(
    stored: &Stored,
    ends: &Ends,
    position: &Position,
    stopped: Option<&str>,
    files: &Files,
    broker_connected: bool,
) -> Value {
    let mut kinds: BTreeMap<&'static str, u64> = BTreeMap::new();
    for (class, count) in &stored.exclusions {
        let total = kinds.entry(label(*class)).or_default();
        *total = total.saturating_add(*count);
    }
    let exclusions: Vec<_> = kinds.into_iter().collect();
    let (left_out, failures): (Vec<_>, Vec<_>) = stored
        .failures
        .iter()
        .cloned()
        .partition(|(reason, _)| exclusion_meaning(reason).is_some());
    let index = IndexState {
        present: true,
        caught_up: stopped.is_none() && position.caught_up(event_index::RECORD_BYTES as u64),
        indexed_to: position.indexed_to,
        scanned_to: position.scanned_to,
        file_end: position.file_end,
        stopped: stopped.map(str::to_owned),
    };
    session_completeness::assess(&Inputs {
        files,
        totals: &stored.totals,
        ends,
        exclusions: &exclusions,
        exclusion_processes: &stored.exclusion_processes,
        left_out: &left_out,
        failures: &failures,
        content: &stored.content,
        index: &index,
        broker_connected,
    })
}

/// The whole verdict, from the event index brought up to the store until
/// `deadline`, over the `files` read for it. A session with no event store is `unproven` with that cause.
pub fn completeness(
    indexes: &mut Indexes,
    files: &Files,
    broker_connected: bool,
    deadline: Instant,
) -> Result<Value> {
    let Some(index) = indexes.summary_index(deadline)? else {
        return Ok(session_completeness::no_store());
    };
    let stored = Stored::read(index.connection, &index.position)?;
    let ends = event_index::ends(index.connection)?;
    let stopped = index.stopped.as_ref().map(|error| error.message.clone());
    Ok(assess(
        &stored,
        &ends,
        &index.position,
        stopped.as_deref(),
        files,
        broker_connected,
    ))
}
