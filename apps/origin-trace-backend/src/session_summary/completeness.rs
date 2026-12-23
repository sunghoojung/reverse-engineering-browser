//! The session's completeness verdict (session_completeness), fed from the
//! same index position the summary reads, so the two never disagree.
use super::{Stored, exclusion_class, exclusion_meaning, refusals::NO_ANSWER, script_sources};
use crate::{
    error::Result,
    event_index::{self, Ends, Indexes},
    index_db::{Position, SqlResult},
    session_completeness::{
        self, ArtifactNames, Connections, DataUrls, Files, IndexState, Inputs, LeftOut,
        ScriptTexts, Unattributed, WorkerAnswers,
        files::{self, Record, Stores},
    },
    websocket::store::{self, Loss},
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
type Memo = ((String, u64, u64, u64), (ArtifactNames, Loss));
static LAST_NAMES: Mutex<Option<Memo>> = Mutex::new(None);

/// How long an answer spends reading the artifact manifest and the blobs'
/// sizes, and how long one that was asked to read every blob back spends. A
/// read that does not finish keeps its place for the next answer.
const SCAN: Duration = Duration::from_millis(300);
const VERIFY: Duration = Duration::from_secs(8);

/// What a capture exclusion class left out, in words.
fn label(class: u8) -> LeftOut {
    let (one, many) = match exclusion_class(class).map(|(name, _)| name) {
        Some(
            "extension_worker" | "devtools_load" | "service_worker_no_page" | "browser_prefetch",
        ) => ("request no tab caused", "requests no tab caused"),
        Some("memory_cache_reuse" | "non_ordinary_page_reuse") => {
            ("memory-cache reuse", "memory-cache reuses")
        }
        Some("cors_preflight") => ("CORS preflight", "CORS preflights"),
        Some("webui_renderer" | "webui_request") => {
            ("browser-internal page", "browser-internal pages")
        }
        Some("web_transport") => ("WebTransport session", "WebTransport sessions"),
        Some("web_rtc_connection") => ("WebRTC connection", "WebRTC connections"),
        _ => ("browser-internal request", "browser-internal requests"),
    };
    LeftOut { one, many }
}

/// The session folder as the verdict reads it. Read before the event index is
/// locked, so a long read of the blobs holds nothing else up.
pub fn read_files(stores: &Stores<'_>, verify: bool) -> Files {
    files::read(
        stores,
        verify,
        Instant::now() + if verify { VERIFY } else { SCAN },
    )
}

/// The artifact ids the events name, against the manifest the receiver wrote,
/// and what the WebSocket connections lost when a segment of a log is not in it.
/// None while that cannot be said: the index has not read the whole store,
/// the manifest was not read to its end, cannot be read or holds a line that
/// is no artifact (the id may be in it). `texts` is what the script join found
/// for the texts they name by digest, on the same condition.
pub(super) fn names(
    connection: &Connection,
    position: &Position,
    stopped: Option<&str>,
    files: &Files,
    texts: ScriptTexts,
) -> Result<Option<(ArtifactNames, Loss)>> {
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
        && let Some((last, (names, loss))) = LAST_NAMES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        && last == key
    {
        let names = ArtifactNames {
            texts,
            ..names.clone()
        };
        return Ok(Some((names, *loss)));
    }
    let manifest: HashSet<u64> = store.scan.ids.as_slice().iter().copied().collect();
    let (mut names, mut absent) = (ArtifactNames::default(), HashSet::new());
    let mut statement = connection
        .prepare_cached("SELECT artifact, failed, unanswered FROM artifact_refs ORDER BY artifact")
        .sql()?;
    let mut rows = statement.query([]).sql()?;
    while let Some(row) = rows.next().sql()? {
        let id = row.get::<_, i64>(0).sql()? as u64;
        let failed = row.get::<_, i64>(1).sql()? != 0;
        names.named += 1;
        if manifest.contains(&id) {
            names.stored += 1;
            names.answered_late += row.get::<_, i64>(2).sql()? as u64;
        } else if failed {
            names.failed += 1;
        } else {
            names.unaccounted += 1;
            absent.insert(id);
            if names.examples.len() < EXAMPLES {
                names.examples.push(id);
            }
        }
    }
    let loss = store::session_loss(connection, &absent, &manifest)?;
    if let Some(key) = key {
        *LAST_NAMES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((key, (names.clone(), loss)));
    }
    Ok(Some((ArtifactNames { texts, ..names }, loss)))
}

/// The `artifact_capture_failed` reasons that are failures, and how many
/// transfers may be stored or not. A failure that says only that the receiver
/// had not answered when the capture ended is none once the manifest holds the
/// artifact, and is one only when nothing can still store it.
pub(super) fn failures(
    stored: &Stored,
    names: Option<&ArtifactNames>,
    files: &Files,
    broker_connected: bool,
) -> (Vec<(String, u64)>, u64) {
    let settled = names.is_some()
        && !broker_connected
        && files.broker_active != Some(true)
        && files.receiver_active != Some(true);
    let mut unknown = 0;
    let failures = stored
        .failures
        .iter()
        .filter_map(|(reason, count)| {
            if reason != NO_ANSWER {
                return Some((reason.clone(), *count));
            }
            let open = count.saturating_sub(names.map_or(0, |names| names.answered_late));
            if !settled {
                unknown = open;
            }
            (settled && open > 0).then(|| (reason.clone(), open))
        })
        .collect();
    (failures, unknown)
}

/// The verdict at the position the index stands at.
pub(super) fn assess(
    stored: &Stored,
    ends: &Ends,
    position: &Position,
    stopped: Option<&str>,
    names: Option<&(ArtifactNames, Loss)>,
    files: &Files,
    broker_connected: bool,
) -> Value {
    let mut kinds: BTreeMap<LeftOut, u64> = BTreeMap::new();
    for (class, count) in &stored.exclusions {
        let total = kinds.entry(label(*class)).or_default();
        *total = total.saturating_add(*count);
    }
    let exclusions: Vec<_> = kinds.into_iter().collect();
    let (failures, unanswered) = failures(
        stored,
        names.map(|(names, _)| names),
        files,
        broker_connected,
    );
    let (left_out, failures): (Vec<_>, Vec<_>) = failures
        .into_iter()
        .partition(|(reason, _)| exclusion_meaning(reason).is_some());
    let index = IndexState {
        present: true,
        caught_up: stopped.is_none() && position.caught_up(event_index::RECORD_BYTES as u64),
        indexed_to: position.indexed_to,
        scanned_to: position.scanned_to,
        file_end: position.file_end,
        long_line: position.long_line,
        stopped: stopped.map(str::to_owned),
    };
    session_completeness::assess(&Inputs {
        files,
        totals: &stored.totals,
        ends,
        exclusions: &exclusions,
        exclusion_records: &stored.exclusion_records,
        names: names.map(|(names, _)| names),
        connections: Connections {
            recorder: stored.sockets.recorder,
            loss: names.map_or(stored.sockets.loss, |(_, loss)| *loss),
        },
        left_out: &left_out,
        failures: &failures,
        unanswered,
        content: &stored.content,
        unattributed: Unattributed {
            blocks: stored.unattributed_blocks,
            lists: stored.unattributed_lists,
        },
        // A content session records the headers of every request.
        worker_answers: WorkerAnswers {
            unrecorded: stored.worker_answers.answers,
            races: stored.worker_answers.races,
            content: stored.count("request_headers") > 0,
        },
        open_requests: stored.open_requests,
        data_urls: stored.data_urls,
        index: &index,
        broker_connected,
    })
}

/// The verdict of a session whose event store is not there. A broker that
/// left a stop record wrote one, so it is gone and what was in it is lost.
/// With no such record nothing says there ever was one.
pub(super) fn without_store(files: &Files, broker_connected: bool) -> Value {
    if !matches!(files.broker_stop, Record::Present(_)) {
        return session_completeness::no_store();
    }
    session_completeness::assess(&Inputs {
        files,
        totals: &Stored::empty().totals,
        ends: &Ends::default(),
        exclusions: &[],
        exclusion_records: &session_completeness::ExclusionRecords::new(),
        names: None,
        connections: Connections::default(),
        left_out: &[],
        failures: &[],
        unanswered: 0,
        content: &[],
        unattributed: Unattributed::default(),
        worker_answers: WorkerAnswers::default(),
        open_requests: 0,
        data_urls: DataUrls::default(),
        index: &IndexState::default(),
        broker_connected,
    })
}

/// Causes that name a file of the session that is gone or is not what was
/// written. Each is a check of the summary too, since what it holds is then
/// missing from every other answer without a word.
const FILE_CAUSES: [&str; 5] = [
    "store_missing",
    "derived_store_missing",
    "derived_store_damaged",
    "recording_files_missing",
    "recording_files_damaged",
];

pub(super) fn file_checks(verdict: &Value) -> Vec<Value> {
    verdict["causes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cause| {
            let code = cause["code"].as_str()?;
            FILE_CAUSES.contains(&code).then(|| {
                let severity = if cause["certainty"] == "loss" {
                    "error"
                } else {
                    "warning"
                };
                super::check(code, severity, cause["message"].as_str().unwrap_or(""))
            })
        })
        .collect()
}

/// The whole verdict, from the event index brought up to the store until
/// `deadline`, over the `files` read for it.
pub fn completeness(
    indexes: &mut Indexes,
    artifacts: &Path,
    files: &Files,
    broker_connected: bool,
    deadline: Instant,
) -> Result<Value> {
    let Some(index) = indexes.summary_index(deadline)? else {
        return Ok(without_store(files, broker_connected));
    };
    let stored = Stored::read(index.connection, &index.position, artifacts, files)?;
    let ends = event_index::ends(index.connection)?;
    let stopped = index.stopped.as_ref().map(|error| error.message.clone());
    let texts = script_sources::join(index.connection, artifacts, deadline)?.texts();
    let named = names(
        index.connection,
        &index.position,
        stopped.as_deref(),
        files,
        texts,
    )?;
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
