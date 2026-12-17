//! The session's completeness verdict (session_completeness), fed from the
//! same index position the summary reads, so the two never disagree.
use super::{Stored, exclusion_class, exclusion_meaning};
use crate::{
    error::Result,
    event_index::{self, Ends, Indexes},
    index_db::{Position, SqlResult},
    session_completeness::{self, ArtifactNames, Files, IndexState, Inputs, files},
};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

/// Ids listed for an artifact the events name that nothing holds.
const EXAMPLES: usize = 8;

/// The last comparison of the events' artifact ids with the manifest, by what
/// it was made from, so the summary, which is read often, does not make it
/// again for the same index position and the same read of the manifest.
type Memo = ((String, u64, u64, u64), ArtifactNames);
static LAST_NAMES: Mutex<Option<Memo>> = Mutex::new(None);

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

/// The artifact ids the events name, against the manifest the receiver wrote.
/// None while that cannot be said: the index has not read the whole store,
/// the manifest was not read to its end, cannot be read or holds a line that
/// is no artifact (the id may be in it).
pub(super) fn names(
    connection: &Connection,
    position: &Position,
    stopped: Option<&str>,
    files: &Files,
) -> Result<Option<ArtifactNames>> {
    use session_completeness::artifact_store::Manifest;
    let store = &files.artifact_store;
    let readable = matches!(store.manifest, Manifest::Absent | Manifest::Present { .. });
    if stopped.is_some()
        || !position.caught_up(event_index::RECORD_BYTES as u64)
        || !readable
        || !store.scan.done
        || store.scan.damaged() > 0
    {
        return Ok(None);
    }
    let key = connection.path().map(|path| {
        (
            path.to_owned(),
            position.indexed_to,
            store.scan.offset(),
            store.scan.entries,
        )
    });
    if let Some(key) = &key
        && let Some((last, names)) = LAST_NAMES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        && last == key
    {
        return Ok(Some(names.clone()));
    }
    let manifest: HashSet<u64> = store.scan.ids.as_slice().iter().copied().collect();
    let mut names = ArtifactNames::default();
    let mut statement = connection
        .prepare_cached("SELECT artifact, failed FROM artifact_refs ORDER BY artifact")
        .sql()?;
    let mut rows = statement.query([]).sql()?;
    while let Some(row) = rows.next().sql()? {
        let id = row.get::<_, i64>(0).sql()? as u64;
        let failed = row.get::<_, i64>(1).sql()? != 0;
        names.named += 1;
        if manifest.contains(&id) {
            names.stored += 1;
        } else if failed {
            names.failed += 1;
        } else {
            names.unaccounted += 1;
            if names.examples.len() < EXAMPLES {
                names.examples.push(id);
            }
        }
    }
    if let Some(key) = key {
        *LAST_NAMES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((key, names.clone()));
    }
    Ok(Some(names))
}

/// The verdict at the position the index stands at.
pub(super) fn assess(
    stored: &Stored,
    ends: &Ends,
    position: &Position,
    stopped: Option<&str>,
    names: Option<&ArtifactNames>,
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
        exclusion_records: &stored.exclusion_records,
        names,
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
    let named = names(index.connection, &index.position, stopped.as_deref(), files)?;
    Ok(assess(
        &stored,
        &ends,
        &index.position,
        stopped.as_deref(),
        named.as_ref(),
        files,
        broker_connected,
    ))
}
