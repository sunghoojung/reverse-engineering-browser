//! One read that answers "did this capture work?" for the whole session:
//! event counts by type and frame, artifact digests, gap reasons and capture
//! state, with a short list of checks that name what looks wrong. The counts
//! are folded as records arrive, into the event index (`event_index`, with
//! `Fold`) and the artifact lookup index, so a session of any length is
//! summarized from a few rows. It is counts, identifiers and origin labels
//! only; it never includes payloads, source or bodies.
use crate::{
    artifact_lookup, chromium_names,
    config::JsDispatchWorkers,
    count_text::plural,
    error::Result,
    event_index::{self, Indexes},
    evidence,
    index_db::{self, Position, SqlResult},
    request_tabs::RequestTabs,
    session_completeness, session_context,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

mod completeness;
mod connections;
mod data_urls;
mod dispatch_sites;
mod event_counts;
mod exclusions;
mod header_coverage;
mod meanings;
mod refusals;
mod script_sources;
mod stored;
#[cfg(test)]
mod tests;
mod worker_answers;

pub use completeness::{completeness, read_files as completeness_files};
use data_urls::LongUrls;
use event_counts::EventCounts;
use exclusions::{Exclusions, exclusion_class};
use header_coverage::{HeaderCoverage, missing_check};
use meanings::{
    body_case_meaning, content_meaning, exclusion_meaning, failure_meaning, gap_meaning,
    refusal_meaning,
};
pub(crate) use meanings::{
    counts_windows, excluded_by_filter, long_data_url_meaning, script_data_url_meaning,
};
use refusals::Refusals;
pub(crate) use refusals::{kept_body, names_disk_reserve, names_no_answer};
use script_sources::ScriptSources;
use stored::Stored;
use worker_answers::WorkerAnswers;

/// What the answer lists; each list says how many it leaves out.
const FRAMES: usize = 32;
const FRAME_TYPES: usize = 8;
const SESSIONS: usize = 16;
const ARTIFACTS: usize = 32;
const REFUSAL_REASONS: usize = 32;
/// How long a summary folds appended records before it answers from what
/// is indexed. The background indexer folds the rest, and the answer says
/// how far it got.
pub const FOLD: Duration = Duration::from_secs(1);

/// Live state the backend knows outside the stores.
pub struct CaptureState<'a> {
    pub instance_id: &'a str,
    pub capture_mode: &'a str,
    pub broker_connected: bool,
    pub capture_stopped: bool,
    pub artifact_receiver_configured: bool,
    pub artifact_receiver_connected: bool,
}

/// A stored time or identifier for SQL: times stay below 2^63, and
/// identifiers keep their bits (`index_db::key`).
fn clamp(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Adds `delta` to one of the summary's kept counts.
pub(crate) fn bump(transaction: &Transaction<'_>, name: &str, delta: i64) -> Result<()> {
    if delta != 0 {
        transaction
            .prepare_cached(
                "INSERT INTO summary_counts(name, count) VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET count = count + excluded.count",
            )
            .sql()?
            .execute(params![name, delta])
            .sql()?;
    }
    Ok(())
}

/// The kept counts whose names start with `prefix`, by the rest of the name.
pub(crate) fn counts_named(connection: &Connection, prefix: &str) -> Result<BTreeMap<String, u64>> {
    // `;` follows `:` in byte order, so the range is every name with the prefix.
    let end = format!("{};", prefix.trim_end_matches(':'));
    connection
        .prepare_cached(
            "SELECT name, count FROM summary_counts WHERE name > ?1 AND name < ?2 AND count > 0",
        )
        .sql()?
        .query_map(params![prefix, end], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
        })
        .sql()?
        .map(|row| {
            row.map(|(name, count)| (name[prefix.len()..].to_owned(), count))
                .sql()
        })
        .collect()
}

pub(crate) fn count_named(connection: &Connection, name: &str) -> Result<u64> {
    Ok(connection
        .prepare_cached("SELECT count FROM summary_counts WHERE name = ?1")
        .sql()?
        .query_row([name], |row| row.get::<_, i64>(0))
        .optional()
        .sql()?
        .map_or(0, |count| count as u64))
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
}

/// Keeps the larger of a producer's stored and newest cumulative count.
fn write_newest(
    transaction: &Transaction<'_>,
    kind: i64,
    session: u64,
    process: u64,
    class: u8,
    count: u64,
) -> Result<()> {
    transaction
        .prepare_cached(
            "INSERT INTO summary_newest(kind, session, process, class, count) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(kind, session, process, class) DO UPDATE SET count = max(count, excluded.count)",
        )
        .sql()?
        .execute(params![
            kind,
            index_db::key(session),
            index_db::key(process),
            class,
            clamp(count)
        ])
        .sql()?;
    Ok(())
}

/// The summary's part of the event index fold: each valid record's counts,
/// merged into the stored ones when the fold commits.
#[derive(Default)]
pub(crate) struct Fold {
    events: EventCounts,
    exclusions: Exclusions,
    request_tabs: RequestTabs,
    refusals: Refusals,
    header_coverage: HeaderCoverage,
    worker_answers: WorkerAnswers,
    long_urls: LongUrls,
    script_sources: ScriptSources,
    dispatch_sites: dispatch_sites::Folded,
}
impl Fold {
    pub(crate) fn record(&mut self, event: &Value) {
        self.events.record(event);
        self.exclusions.record(event);
        self.request_tabs.record(event);
        self.refusals.record(event);
        self.header_coverage.record(event);
        self.worker_answers.record(event);
        self.long_urls.record(event);
        self.script_sources.record(event);
        self.dispatch_sites.record(event);
    }

    pub(crate) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        self.events.write(transaction)?;
        self.exclusions.write(transaction)?;
        self.request_tabs.write(transaction)?;
        self.refusals.write(transaction)?;
        self.header_coverage.write(transaction)?;
        self.worker_answers.write(transaction)?;
        self.long_urls.write(transaction)?;
        self.script_sources.write(transaction)?;
        self.dispatch_sites.write(transaction)
    }
}

fn check(code: &str, severity: &str, message: impl Into<String>) -> Value {
    json!({"code": code, "severity": severity, "message": message.into()})
}

/// The summary of the whole session, from the event index and the artifact
/// lookup index, each first brought up to its store until `deadline`. A store
/// still being indexed is summarized as far as its index reaches, which the
/// answer's scopes and a `summary_indexing` check say.
pub fn build(
    indexes: &mut Indexes,
    artifacts: &Path,
    state: &CaptureState<'_>,
    deadline: Instant,
) -> Result<Value> {
    let manifest = artifact_lookup::summary(artifacts, ARTIFACTS, deadline)?;
    // Read before the event index is, as the verdict's own read does.
    let stores = indexes.stores(artifacts);
    let files = completeness::read_files(&stores, false);
    let store = stores.events.to_path_buf();
    let (position, stopped, stored, scripts, script_checks, dispatch, ends, names, indexed) =
        match indexes.summary_index(deadline)? {
            Some(index) => {
                let stored = Stored::read(index.connection, &index.position, artifacts, &files)?;
                let texts = script_sources::join(index.connection, artifacts, deadline)?;
                let (scripts, script_checks) = script_sources::document(index.connection, &texts)?;
                let dispatch =
                    dispatch_sites::document(index.connection, &store, artifacts, deadline)?;
                let ends = event_index::ends(index.connection)?;
                let names = completeness::names(
                    index.connection,
                    &index.position,
                    index.stopped.as_ref().map(|error| error.message.as_str()),
                    &files,
                    texts.texts(),
                )?;
                (
                    index.position,
                    index.stopped,
                    stored,
                    scripts,
                    script_checks,
                    dispatch,
                    ends,
                    names,
                    true,
                )
            }
            None => (
                Position {
                    epoch: String::new(),
                    indexed_to: 0,
                    scanned_to: 0,
                    file_end: 0,
                    long_line: false,
                    reopened: false,
                },
                None,
                Stored::empty(),
                script_sources::empty_document(),
                Vec::new(),
                (None, Vec::new()),
                event_index::Ends::default(),
                None,
                false,
            ),
        };
    let events_scope = if stopped.is_some() {
        "stopped"
    } else if position.caught_up(event_index::RECORD_BYTES as u64) {
        "store"
    } else {
        "indexing"
    };
    // The same position the counts below describe, so the two never disagree.
    let verdict = if indexed {
        completeness::assess(
            &stored,
            &ends,
            &position,
            stopped.as_ref().map(|error| error.message.as_str()),
            names.as_ref(),
            &files,
            state.broker_connected,
        )
    } else {
        completeness::without_store(&files, state.broker_connected)
    };
    let has_kind = |kind: &str| manifest.by_kind.iter().any(|(name, _)| name == kind);
    let mut checks = Vec::new();
    let live = state.capture_mode == "live";
    if !live {
        checks.push(check(
            "capture_not_live",
            "info",
            format!(
                "This backend is not a live capture (capture_mode={}). It reports stored evidence only.",
                state.capture_mode
            ),
        ));
    } else if state.capture_stopped {
        checks.push(check(
            "capture_stopped",
            "info",
            "Native capture was stopped; no new events will arrive in this session.",
        ));
    } else if !state.broker_connected {
        checks.push(check(
            "broker_disconnected",
            "warning",
            "The native capture broker is not connected; no new events will arrive.",
        ));
    }
    if state.artifact_receiver_configured && !state.artifact_receiver_connected && live {
        checks.push(check(
            "artifact_receiver_disconnected",
            "warning",
            "The artifact receiver is not connected; new scripts and Wasm modules are not being stored.",
        ));
    }
    if let Some(note) = chromium_names::of_another_version(&files.configuration) {
        checks.push(check(
            "chromium_names_of_another_version",
            "warning",
            format!(
                "{note} They name cookie reasons, priorities and schemes, referrer policies, resource types, CSP directives and network errors."
            ),
        ));
    }
    // Without its file the store reads as empty, which its own check explains.
    let missing_files = completeness::file_checks(&verdict);
    let store_gone = missing_files
        .iter()
        .any(|check| check["code"] == "store_missing");
    checks.extend(missing_files);
    if stored.total == 0 && events_scope == "store" && !store_gone {
        checks.push(check(
            "no_events",
            "warning",
            if live {
                "No events are stored yet. Open a page in the capture browser, then wait for events."
            } else {
                "This session holds no events."
            },
        ));
    }
    let compiled = stored.count("module_compiled");
    if compiled > 0 && !has_kind("wasm") {
        checks.push(check(
            "wasm_without_artifacts",
            "warning",
            format!(
                "{compiled} Wasm module_compiled events but no stored Wasm artifact. Check the artifact receiver and that the capture category mask includes Artifact (1024)."
            ),
        ));
    }
    // The most frequent reasons each have a check, in name order; the rest
    // share one, which says how many reasons it holds.
    let (reasons, unanswered) = completeness::failures(
        &stored,
        names.as_ref().map(|(names, _)| names),
        &files,
        state.broker_connected,
    );
    if unanswered > 0 {
        let mut item = check(
            "artifact_answers_missing",
            "warning",
            format!(
                "The artifact receiver had not answered {} when the capture ended. The list of stored artifacts says whether those bytes are stored, once it is read to its end and the receiver has stopped.",
                plural(unanswered, "transfer", "transfers")
            ),
        );
        item["count"] = json!(unanswered.to_string());
        checks.push(item);
    }
    let mut failures = reasons.iter().take(REFUSAL_REASONS).collect::<Vec<_>>();
    failures.sort_by(|a, b| a.0.cmp(&b.0));
    for (reason, count) in failures {
        let (severity, message) = match (exclusion_meaning(reason), failure_meaning(reason)) {
            (Some(meaning), _) => (
                "info",
                format!(
                    "{} left out on purpose ({reason}): {meaning}. This is not a loss.",
                    plural(*count, "record of buffers", "records of buffers")
                ),
            ),
            (None, Some(meaning)) => (
                "warning",
                format!(
                    "{} failed ({reason}): {meaning}. Those bytes are not stored.",
                    plural(*count, "artifact capture", "artifact captures")
                ),
            ),
            (None, None) => (
                "warning",
                format!(
                    "{} failed ({reason}); those bytes are not stored.",
                    plural(*count, "artifact capture", "artifact captures")
                ),
            ),
        };
        let mut item = check("artifact_capture_failed", severity, message);
        item["reason"] = json!(reason);
        item["count"] = json!(count.to_string());
        checks.push(item);
    }
    let rest = &reasons[reasons.len().min(REFUSAL_REASONS)..];
    if !rest.is_empty() {
        let count = rest
            .iter()
            .fold(0u64, |sum, (_, count)| sum.saturating_add(*count));
        let mut item = check(
            "artifact_capture_failed",
            "warning",
            format!(
                "{} failed for {}; those bytes are not stored.",
                plural(count, "artifact capture", "artifact captures"),
                plural(rest.len(), "less frequent reason", "less frequent reasons")
            ),
        );
        item["reason"] = json!("other");
        item["count"] = json!(count.to_string());
        checks.push(item);
    }
    for (category, reason, count) in &stored.content {
        let mut item = check(
            "request_content_not_retained",
            "warning",
            content_meaning(category, reason, *count),
        );
        item["category"] = json!(category);
        item["reason"] = json!(reason);
        item["count"] = json!(count.to_string());
        checks.push(item);
    }
    let urls = stored.data_urls;
    for (code, severity, message, count) in [
        (
            "long_data_urls",
            "info",
            long_data_url_meaning(urls),
            urls.left_out(),
        ),
        (
            "script_data_urls",
            "warning",
            script_data_url_meaning(urls.asked_by_script),
            urls.asked_by_script,
        ),
    ] {
        if count > 0 {
            let mut item = check(code, severity, message);
            item["count"] = json!(count.to_string());
            checks.push(item);
        }
    }
    let (blocks, lists) = (stored.unattributed_blocks, stored.unattributed_lists);
    if blocks > 0 || lists > 0 {
        let mut item = check(
            "network_headers_unattributed",
            "warning",
            format!(
                "{} and {} arrived for requests the capture no longer tracked (ended, or past 4,096 in flight), so they are on no row.",
                plural(blocks, "network header block", "network header blocks"),
                plural(lists, "cookie list", "cookie lists")
            ),
        );
        item["blocks"] = json!(blocks.to_string());
        item["lists"] = json!(lists.to_string());
        checks.push(item);
    }
    for (reason, count) in &stored.missing {
        checks.push(missing_check(reason, *count));
    }
    checks.extend(script_checks);
    let (dispatch_sites, dispatch_checks) = dispatch;
    checks.extend(dispatch_checks);
    let totals = &stored.totals;
    let drops = totals.queue_drops;
    if drops > 0 {
        checks.push(check(
            "queue_drops",
            "warning",
            format!(
                "{} dropped by a full queue and missing from this store.",
                plural(drops, "event was", "events were")
            ),
        ));
    }
    let holes = totals.sequence_gaps;
    if holes > 0 {
        checks.push(check(
            "sequence_gaps",
            "warning",
            format!(
                "{} absent inside the stored events. Browsers through v0.6.0 also skip one for each request body they read, and nothing is lost there.",
                plural(holes, "sequence number is", "sequence numbers are")
            ),
        ));
    }
    // A producer wrote a record the broker refused: a capture bug, and the
    // record is gone but for the refusal standing in its place.
    for refusal in &totals.broker_refusals {
        let mut item = check(
            "broker_refusal",
            "error",
            format!(
                "The broker refused {} {} record{} at validation ({}); only a broker_refusal record stands in for each.",
                refusal.count,
                refusal.category,
                if refusal.count == 1 { "" } else { "s" },
                refusal_meaning(refusal.reason)
            ),
        );
        item["category"] = json!(refusal.category);
        item["reason"] = json!(refusal.reason);
        item["count"] = json!(refusal.count.to_string());
        checks.push(item);
    }
    for gap in &totals.named_gaps {
        let (code, severity) = if excluded_by_filter(&gap.reason) {
            ("sample_policy_excluded", "info")
        } else {
            ("named_gap", "warning")
        };
        let mut meaning = gap_meaning(&gap.reason).to_owned();
        let mut executions = None;
        if counts_windows(&gap.reason) {
            let (count, told) =
                event_index::refused_executions_told(&totals.refused_executions, &gap.reason);
            meaning = format!("{meaning} {told}");
            executions = count;
        }
        let mut item = check(code, severity, meaning);
        if let Some(count) = executions {
            item["stream_executions_left_out"] = json!(count.to_string());
        }
        item["category"] = json!(gap.category);
        item["reason"] = json!(gap.reason);
        item["count"] = json!(gap.count.to_string());
        checks.push(item);
    }
    // A context with no parent document (a shared storage worklet) is not
    // linked by design, so it is a warning; every other reason is a capture bug.
    let mut reasons = stored.unresolved.clone();
    let no_document = reasons.remove("no_document").unwrap_or(0);
    let unresolved: u64 = reasons.values().sum();
    if unresolved > 0 {
        let reasons = reasons
            .iter()
            .map(|(reason, count)| format!("{reason} {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut item = check(
            "network_tab_unresolved",
            "error",
            format!(
                "{} no tab ({reasons}). This is a capture bug, not a property of the page; request_tabs lists them by process and request id, with their reason, for get_events.",
                plural(unresolved, "request has", "requests have")
            ),
        );
        item["count"] = json!(unresolved.to_string());
        checks.insert(0, item);
    }
    if no_document > 0 {
        let mut item = check(
            "network_tab_no_document",
            "warning",
            format!(
                "{} from a context with no parent document, a shared storage worklet, which the renderer cannot name a tab for. The capture does not link them; request_tabs lists them with reason no_document.",
                plural(no_document, "request comes", "requests come")
            ),
        );
        item["count"] = json!(no_document.to_string());
        checks.push(item);
    }
    let excluded = &stored.exclusions;
    let no_tab: u64 = [65, 66, 68, 69]
        .iter()
        .filter_map(|class| excluded.get(class))
        .fold(0, |sum, count| sum.saturating_add(*count));
    if no_tab > 0 {
        let count = |class: u8| excluded.get(&class).copied().unwrap_or(0);
        let mut item = check(
            "no_tab_traffic_excluded",
            "info",
            format!(
                "{} not recorded (extension workers {}, DevTools loads {}, service workers no page used {}, browser prefetches with no page {}). These are named exclusions, not gaps.{}",
                plural(
                    no_tab,
                    "request no tab caused was",
                    "requests no tab caused were"
                ),
                count(65),
                count(66),
                count(68),
                count(69),
                if count(65) > 0 {
                    " Extension traffic in Advanced options of New Live Session… (extension_traffic for an agent session) records the extension workers' requests."
                } else {
                    ""
                }
            ),
        );
        item["count"] = json!(no_tab.to_string());
        checks.push(item);
    }
    if let Some(&reuses) = excluded.get(&70) {
        let mut item = check(
            "memory_cache_reuse_not_recorded",
            "info",
            format!(
                "{} counted, not recorded: renderers from an earlier build recorded at most 4,096 per capture configuration. This is a named exclusion, not a gap. Reuses in pages that are not ordinary (an SVG image's own document or a page popup), which no tab owns, are counted apart as non_ordinary_page_reuse.",
                plural(reuses, "memory-cache reuse was", "memory-cache reuses were")
            ),
        );
        item["count"] = json!(reuses.to_string());
        checks.push(item);
    }
    if let Some(&preflights) = excluded.get(&72) {
        let mut item = check(
            "cors_preflight_not_recorded",
            "info",
            format!(
                "{} counted, not recorded, because the browser tells them only for requests whose content is recorded, and never for a shared worker's. Each request and redirect that needed one is counted, which is an upper bound: one whose answer the browser still held, or whose request Shields blocked, was not sent. This is a named exclusion, not a gap.",
                plural(preflights, "CORS preflight was", "CORS preflights were")
            ),
        );
        item["count"] = json!(preflights.to_string());
        checks.push(item);
    }
    let (sockets, socket_checks) = connections::document(
        &stored,
        names.as_ref().map(|(_, loss)| *loss),
        events_scope != "indexing",
    );
    checks.extend(socket_checks);
    // Internal-scheme loads and the requests WebUI renderers sent through the proxy.
    let internal_request = |class: u8| class < 64 || class == 67;
    let requests: u64 = excluded
        .iter()
        .filter(|(class, _)| internal_request(**class))
        .fold(0, |sum, (_, count)| sum.saturating_add(*count));
    let renderers = excluded.get(&64).copied().unwrap_or(0);
    if requests > 0 || renderers > 0 {
        let by_class = excluded
            .iter()
            .filter(|(class, _)| internal_request(**class))
            .map(|(class, count)| format!("{} {count}", exclusion_class(*class).unwrap().0))
            .collect::<Vec<_>>()
            .join(", ");
        let mut parts = Vec::new();
        if requests > 0 {
            parts.push(format!(
                "{} not recorded ({by_class})",
                plural(
                    requests,
                    "browser-internal request was",
                    "browser-internal requests were"
                )
            ));
        }
        if renderers > 0 {
            parts.push(format!(
                "{} not admitted",
                plural(
                    renderers,
                    "WebUI renderer process was",
                    "WebUI renderer processes were"
                )
            ));
        }
        let mut item = check(
            "browser_internal_excluded",
            "info",
            format!(
                "{}. These are named exclusions, not gaps. Browser-internal traffic in Advanced options of New Live Session… (browser_internal for an agent session) records them.",
                parts.join("; ")
            ),
        );
        item["count"] = json!(requests.to_string());
        checks.push(item);
    }
    if totals.malformed_lines > 0 {
        let one = totals.malformed_lines == 1;
        let mut item = check(
            "malformed_lines",
            "warning",
            format!(
                "{} of the event store {} not a valid event, so no count here includes {}: {}. The records around {} are read.",
                plural(totals.malformed_lines, "line", "lines"),
                if one { "is" } else { "are each" },
                if one { "it" } else { "them" },
                totals.unreadable.places(),
                if one { "it" } else { "them" },
            ),
        );
        item["count"] = json!(totals.malformed_lines.to_string());
        checks.push(item);
    }
    // An index that cannot be brought up to its store counts none of what
    // follows.
    let unreadable = |code: &str, error: &str, store: &str, to: u64, end: u64| {
        check(
            code,
            "error",
            format!(
                "{}, so these counts cover the first {} of the {store}'s {} and nothing after it.",
                error.trim_end_matches('.'),
                mib(to),
                mib(end)
            ),
        )
    };
    if let Some(error) = &stopped {
        checks.push(unreadable(
            "events_unreadable",
            &error.message,
            "event store",
            position.indexed_to,
            position.file_end,
        ));
    }
    if let Some(error) = &manifest.stopped {
        checks.push(unreadable(
            "artifact_manifest_unreadable",
            error,
            "artifact manifest",
            manifest.indexed_to,
            manifest.file_end,
        ));
    }
    if manifest.unreadable.lines > 0 {
        let one = manifest.unreadable.lines == 1;
        let mut item = check(
            "artifact_manifest_damaged",
            "warning",
            format!(
                "{} of the artifact manifest {} not counted here: {}. Every other artifact is read as usual.",
                plural(manifest.unreadable.lines, "line", "lines"),
                if one { "is" } else { "are" },
                manifest.unreadable.places()
            ),
        );
        item["count"] = json!(manifest.unreadable.lines.to_string());
        checks.push(item);
    }
    let mut indexing = Vec::new();
    if events_scope == "indexing" {
        indexing.push(format!(
            "the events up to {} of {}",
            mib(position.indexed_to),
            mib(position.file_end)
        ));
    }
    if !manifest.complete && manifest.stopped.is_none() {
        indexing.push(format!(
            "the artifact manifest up to {} of {}",
            mib(manifest.indexed_to),
            mib(manifest.file_end)
        ));
    }
    if !indexing.is_empty() {
        checks.push(check(
            "summary_indexing",
            "info",
            format!(
                "The backend is still indexing this session, so these counts cover {}. Read the summary again shortly.",
                indexing.join(" and ")
            ),
        ));
    }
    let items = manifest
        .newest
        .iter()
        .map(|artifact| {
            let mut item = json!({});
            for key in [
                "artifact_id",
                "kind",
                "session_id",
                "navigation_id",
                "frame_id",
                "capture_origin",
                "byte_size",
                "sha256",
            ] {
                item[key] = artifact[key].clone();
            }
            evidence::copy_completion(artifact, &mut item);
            item["url_label"] = session_context::url_label(&artifact["url"]);
            item
        })
        .collect::<Vec<_>>();
    let mut summary = json!({
        "protocol_version": 2,
        "instance_id": state.instance_id,
        "completeness": session_completeness::digest(&verdict),
        "capture_mode": state.capture_mode,
        "live_admission": session_context::live_admission(state.capture_mode, state.broker_connected),
        "broker_connected": state.broker_connected,
        "capture_stopped": state.capture_stopped,
        "artifact_receiver_configured": state.artifact_receiver_configured,
        "artifact_receiver_connected": state.artifact_receiver_connected,
        "events": stored.events_document(&position, events_scope),
        "request_tabs": stored.request_tabs,
        "exclusions": excluded.iter().map(|(class, count)| {
            let (name, unit) = exclusion_class(*class).unwrap();
            json!({"class": name, "unit": unit, "count": count.to_string()})
        }).collect::<Vec<_>>(),
        "connections": sockets,
        "script_sources": scripts,
        "artifacts": {
            "scope": if manifest.stopped.is_some() { "stopped" } else if manifest.complete { "store" } else { "indexing" },
            "scan_end": manifest.indexed_to.to_string(),
            "store_end": manifest.file_end.to_string(),
            "total": manifest.total.to_string(),
            "by_kind": manifest.by_kind.iter().map(|(kind, count)| (kind.clone(), json!(count.to_string()))).collect::<serde_json::Map<_, _>>(),
            "items_omitted": manifest.total.saturating_sub(items.len() as u64).to_string(),
            "items": items,
        },
        "checks": checks,
    });
    if let Some(section) = dispatch_sites {
        summary["js_dispatch_sites"] = section;
    }
    Ok(summary)
}

/// Says that the launch left out dispatch sites this Brave cannot observe. The
/// stored evidence cannot say it: a site that was never armed leaves no record
/// and no gap, exactly like code that never ran.
pub fn add_js_dispatch_left_out(summary: &mut Value, left_out: Option<u32>) {
    let Some(left_out) = left_out else { return };
    let mut item = check(
        "js_dispatch_sites_left_out",
        "warning",
        format!(
            "{left_out} JavaScript dispatch sites were not armed: this Brave was built before handler reads (indexed-read) and if ladders (compare-chain) could be observed. Nothing in this session says whether that code ran. Use the Brave Browser Development build released with this Origin Trace to arm them."
        ),
    );
    item["count"] = json!(left_out.to_string());
    if let Some(checks) = summary["checks"].as_array_mut() {
        checks.push(item);
    }
}

/// Says that this Brave does not record JavaScript dispatch in workers, or that
/// the launcher could not tell. As above, the stored evidence cannot say it.
pub fn add_js_dispatch_workers(summary: &mut Value, workers: Option<JsDispatchWorkers>) {
    let item = match workers {
        None => return,
        Some(JsDispatchWorkers::BrowserUnsupported) => check(
            "js_dispatch_workers_unsupported",
            "warning",
            "JavaScript dispatch was armed in documents only: this Brave was built before workers and worklets could be observed. Nothing in this session says whether a worker ran an armed site. Use the Brave Browser Development build released with this Origin Trace to record them.",
        ),
        Some(JsDispatchWorkers::Unknown) => check(
            "js_dispatch_workers_unknown",
            "warning",
            "The launcher could not tell whether this Brave records JavaScript dispatch in workers and worklets, so a session without such records does not say that no worker ran an armed site.",
        ),
    };
    if let Some(checks) = summary["checks"].as_array_mut() {
        checks.push(item);
    }
}

/// Every request's response body case, counted from the request index's rows,
/// and a check naming the bodies the browser proxy can never see. An index
/// that cannot answer leaves the counts unavailable, with its reason.
pub fn add_response_bodies(summary: &mut Value, counts: std::result::Result<Value, String>) {
    let counts = match counts {
        Ok(counts) => counts,
        Err(reason) => {
            summary["response_bodies"] = json!({"available": false, "reason": reason,
                "complete": false, "requests": "0",
                "snapshots_withheld": "0", "earlier_snapshots": "0", "cases": []});
            return;
        }
    };
    let count = |case: &str| {
        counts["cases"][case]
            .as_str()
            .and_then(|count| count.parse::<u64>().ok())
            .unwrap_or(0)
    };
    // A refused or malformed body may still name an earlier snapshot the
    // receiver holds, which Traffic opens; each case says how many do.
    let earlier = |case: &str| {
        counts["earlier_snapshots"][case]
            .as_str()
            .and_then(|count| count.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let cases = counts["cases"]
        .as_object()
        .map(|cases| {
            cases
                .iter()
                .map(|(case, value)| json!({"case": case, "count": value,
                    "earlier_snapshots": earlier(case).to_string(), "meaning": body_case_meaning(case)}))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let earlier_total = counts["earlier_snapshots"]
        .as_object()
        .map(|cases| {
            cases
                .values()
                .filter_map(|count| count.as_str()?.parse::<u64>().ok())
                .sum::<u64>()
        })
        .unwrap_or(0);
    let (worker, reused, local) = (
        count("service_worker"),
        count("memory_cache"),
        count("renderer_answered"),
    );
    summary["response_bodies"] = json!({
        "available": true, "reason": null,
        "complete": counts["complete"], "requests": counts["requests"],
        "snapshots_withheld": counts["snapshots_withheld"].as_str().unwrap_or("0"),
        "earlier_snapshots": earlier_total.to_string(), "cases": cases,
    });
    let withheld = counts["snapshots_withheld"]
        .as_str()
        .and_then(|count| count.parse::<u64>().ok())
        .unwrap_or(0);
    if withheld > 0 {
        let mut item = check(
            "response_snapshots_withheld",
            "info",
            format!(
                "{} had a snapshot withheld while {} arrived, so {} newest snapshot is older than the schedule would make it. Each snapshot copies the body so far, and one body's snapshots together copy at most four times what it kept plus 64 MiB (protocol/native-network-v3.md); the body itself is retained whole when it ends.",
                plural(withheld, "response body", "response bodies"),
                if withheld == 1 { "it" } else { "they" },
                if withheld == 1 { "its" } else { "their" }
            ),
        );
        item["count"] = json!(withheld.to_string());
        if let Some(checks) = summary["checks"].as_array_mut() {
            checks.push(item);
        }
    }
    if worker + reused + local > 0 {
        let mut item = check(
            "response_bodies_not_observed",
            "info",
            format!(
                "{} never reached the browser proxy, so {} not retained under {} own request: {worker} served by a service worker whose answer has no record, {reused} reused from the memory cache and {local} answered in the renderer. Traffic links a reuse to the request whose response it reused, and a service worker answer to the worker's own fetch of the same URL, when those were retained.",
                plural(worker + reused + local, "response", "responses"),
                if worker + reused + local == 1 {
                    "its body is"
                } else {
                    "their bodies are"
                },
                if worker + reused + local == 1 {
                    "its"
                } else {
                    "their"
                }
            ),
        );
        item["count"] = json!((worker + reused + local).to_string());
        if let Some(checks) = summary["checks"].as_array_mut() {
            checks.push(item);
        }
    }
}
