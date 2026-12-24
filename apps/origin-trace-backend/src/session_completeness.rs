//! Whether a stored session holds everything its capture produced, decided
//! once from the files on disk (protocol/capture-completeness-v1.md).
//!
//! The verdict is `complete` only when every record that could prove it is
//! present and agrees: the broker's and the receiver's stop records say they
//! stopped, nothing was dropped or refused, every stream the browser opened
//! reported its final counts and those counts add up to what the store holds.
//! Anything missing makes the verdict `incomplete` with a cause that names
//! the count, the process or stream and the evidence it touches; what the
//! capture left out on purpose is named as an exclusion and does not.
//!
//! A cause is a `loss` when evidence is proven absent, `unproven` when a
//! record needed to show completeness is missing (so nothing can be claimed),
//! and an `exclusion` when the omission was a setting. `unproven` can never
//! read as complete: a session that predates these records is `unproven`
//! for that reason alone.
use crate::count_text::plural;
use crate::event_index::{Ends, ReportedStream, Totals};
use crate::session_summary::{long_data_url_meaning, script_data_url_meaning};
use crate::websocket::{records::Recorder, store::Loss};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub mod artifact_store;
mod broker;
mod derived_stores;
pub mod files;
mod gaps;
mod page_ended;
mod receiver;
pub mod recording;
mod recording_files;
mod stop_schema;
mod streams;
#[cfg(test)]
mod tests;

pub use files::Files;

pub const SCHEMA: &str = "reb-capture-completeness-v1";
/// Streams and reasons a cause lists by name; it says how many it left out.
const LISTED: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Certainty {
    Loss,
    Unproven,
    Exclusion,
}

impl Certainty {
    fn name(self) -> &'static str {
        match self {
            Self::Loss => "loss",
            Self::Unproven => "unproven",
            Self::Exclusion => "exclusion",
        }
    }
}

/// One reason the verdict is not `complete`.
#[derive(Clone, Debug)]
pub struct Cause {
    code: &'static str,
    certainty: Certainty,
    message: String,
    /// A decimal string, as every count in the HTTP contract is.
    count: Option<String>,
    detail: Map<String, Value>,
}

impl Cause {
    fn new(code: &'static str, certainty: Certainty, message: impl Into<String>) -> Self {
        Self {
            code,
            certainty,
            message: message.into(),
            count: None,
            detail: Map::new(),
        }
    }

    fn count(mut self, count: u64) -> Self {
        self.count = Some(count.to_string());
        self
    }

    /// A count that may exceed 64 bits, where counts of any size are added.
    fn count_wide(mut self, count: u128) -> Self {
        self.count = Some(count.to_string());
        self
    }

    fn with(mut self, key: &str, value: Value) -> Self {
        self.detail.insert(key.to_owned(), value);
        self
    }

    fn json(&self) -> Value {
        let mut cause = json!({"code": self.code, "certainty": self.certainty.name(),
            "message": self.message});
        if let Some(count) = &self.count {
            cause["count"] = json!(count);
        }
        for (key, value) in &self.detail {
            cause[key] = value.clone();
        }
        cause
    }
}

/// How far the event index reaches, so a verdict over a part of the store
/// says so.
#[derive(Clone, Debug, Default)]
pub struct IndexState {
    pub present: bool,
    pub caught_up: bool,
    pub indexed_to: u64,
    pub scanned_to: u64,
    pub file_end: u64,
    /// The last line has no newline and is already longer than any record. The
    /// totals count it as a line that is no event.
    pub long_line: bool,
    /// Why the index cannot read past `indexed_to`, when it cannot.
    pub stopped: Option<String>,
}

impl IndexState {
    /// The index exists and has not reached the end of the store yet, so every
    /// number taken from it describes a part of the session. A verdict over it
    /// reports only that, and nothing computed from the part not indexed: the
    /// part missing is exactly where an end record or a record a count needs
    /// may sit.
    pub fn behind(&self) -> bool {
        self.present && !self.caught_up && self.stopped.is_none()
    }
}

/// What one `capture_exclusion` record counts: the class and the unit the
/// browser counts it in (requests, renderer processes or reuses), and its
/// newest cumulative count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExclusionCount {
    pub class: &'static str,
    pub unit: &'static str,
    pub count: u64,
}

/// The exclusion records by (session, carrier, process).
pub type ExclusionRecords = BTreeMap<(u64, u64, u64), Vec<ExclusionCount>>;

/// The artifacts the event records name, compared with the artifact manifest
/// (protocol/capture-completeness-v1.md, "Artifacts the events name").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtifactNames {
    /// Distinct artifact ids the events name in their headers.
    pub named: u64,
    /// Of those, ids a manifest entry holds.
    pub stored: u64,
    /// Ids no manifest entry holds that an `artifact_capture_failed` event
    /// names: the browser's own account that they are not stored.
    pub failed: u64,
    /// Failure events of the stored ids that say only that the receiver had
    /// not answered when the capture ended: it answered later, by storing them.
    pub answered_late: u64,
    /// Ids no manifest entry holds and no failure event names.
    pub unaccounted: u64,
    /// The first few of them, lowest first.
    pub examples: Vec<u64>,
    /// The script texts the events name by digest instead.
    pub texts: ScriptTexts,
}

/// The script texts the `script_compiled` records say were sent to the artifact
/// receiver, looked up by digest among what is stored
/// (protocol/capture-completeness-v1.md, "Script texts the records name").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptTexts {
    /// Distinct texts that no stored source or body holds.
    pub missing: u64,
    /// Distinct texts not looked up, or not found while the index of the
    /// manifest was still behind it.
    pub unchecked: u64,
}

/// What a capture exclusion left out, for one and for more of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LeftOut {
    pub one: &'static str,
    pub many: &'static str,
}

/// Header blocks and cookie lists a content capture took in and could put on
/// no request (`network_headers_unattributed`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unattributed {
    pub blocks: u64,
    pub lists: u64,
}

/// The URLs that name no server, such as `data:` URLs, longer than the start
/// their record keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataUrls {
    /// Whole in the session as a canvas image a script read out.
    pub canvas_images: u64,
    /// The other ones a script asked for.
    pub asked_by_script: u64,
    /// A page's inline images and the rest, whose records do not say that a
    /// script asked.
    pub others: u64,
}

impl DataUrls {
    /// The ones left short on purpose, that no record ties to a script whose
    /// bytes may be gone.
    pub fn left_out(self) -> u64 {
        self.canvas_images.saturating_add(self.others)
    }
}

/// Requests a service worker answered whose answer no record holds, those that
/// raced one against the network and may have been, and whether the session
/// keeps what requests carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerAnswers {
    pub unrecorded: u64,
    pub races: u64,
    pub content: bool,
}

/// What the browser said of the WebSocket connections it records, and what
/// their stored messages miss (protocol/native-websocket-v1.md).
#[derive(Clone, Copy, Debug, Default)]
pub struct Connections {
    /// None when no `websocket_recorder` record is stored: nothing looked.
    pub(crate) recorder: Option<Recorder>,
    pub(crate) loss: Loss,
}

/// Everything the verdict reads. The index parts come from the event index at
/// one position, the files from the session folder.
pub struct Inputs<'a> {
    pub files: &'a Files,
    pub totals: &'a Totals,
    pub ends: &'a Ends,
    /// Capture exclusions by what they left out, summed over classes.
    pub exclusions: &'a [(LeftOut, u64)],
    /// The exclusion records (`capture_exclusion`) by (session, carrier,
    /// process): the stream that carries them and the process whose requests
    /// they count, each with its classes and the browser's newest count. A
    /// stream end's `excluded_events` is backed only by one carried by the
    /// stream that carries the end record, the browser's own.
    pub exclusion_records: &'a ExclusionRecords,
    /// The artifacts the events name against the manifest, or none when they
    /// could not be compared (the index is behind, or the manifest was not read
    /// to its end or is damaged).
    pub names: Option<&'a ArtifactNames>,
    pub connections: Connections,
    /// `artifact_capture_failed` reasons the capture leaves out on purpose,
    /// and those that are failures.
    pub left_out: &'a [(String, u64)],
    pub failures: &'a [(String, u64)],
    /// Transfers the receiver had not answered when the capture ended, that the
    /// manifest does not say are stored and could not yet say are not.
    pub unanswered: u64,
    pub content: &'a [(String, String, u64)],
    pub unattributed: Unattributed,
    pub worker_answers: WorkerAnswers,
    /// Requests that started and have no recorded end.
    pub open_requests: u64,
    pub data_urls: DataUrls,
    pub index: &'a IndexState,
    /// The backend sees a live broker, whatever the lock says.
    pub broker_connected: bool,
}

/// A count as the HTTP contract writes one.
fn text(count: u64) -> String {
    count.to_string()
}

/// A bounded list of `{session_id, process_id, ...}` objects.
fn listed(items: Vec<Value>) -> (Value, u64) {
    let omitted = items.len().saturating_sub(LISTED) as u64;
    (
        Value::Array(items.into_iter().take(LISTED).collect()),
        omitted,
    )
}

/// A count that may exceed 64 bits, as the contract writes one.
fn wide(count: u128) -> String {
    count.to_string()
}

/// A session that holds no WebSocket says whether anything looked for one, and
/// a connection whose messages are not all stored how many are not.
fn connections(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    if !inputs.index.present || inputs.index.behind() {
        return;
    }
    let Connections { recorder, loss } = inputs.connections;
    let not_recorded = match recorder {
        None => Some((
            "This browser did not record or count WebSocket, WebTransport and WebRTC connections, so the session cannot say whether there were any. This is a named exclusion, not a loss.",
            "WebSocket, WebTransport and WebRTC connections",
        )),
        Some(recorder) if !recorder.others => Some((
            "This browser recorded WebSocket connections but did not count WebTransport and WebRTC connections, so the session cannot say whether there were any. This is a named exclusion, not a loss.",
            "WebTransport and WebRTC connections",
        )),
        Some(_) => None,
    };
    if let Some((message, kind)) = not_recorded {
        causes.push(
            Cause::new("connections_not_recorded", Certainty::Exclusion, message)
                .with("kind", json!(kind)),
        );
    }
    if loss.total() > 0 {
        causes.push(
            Cause::new(
                "websocket_messages_lost",
                Certainty::Loss,
                format!(
                    "{} not stored whole ({} sent, {} received). {} The reads of a connection name each place where messages are missing.",
                    plural(loss.total(), "WebSocket message is", "WebSocket messages are"),
                    loss.messages[0],
                    loss.messages[1],
                    match loss.segments {
                        0 => "The segments of the logs are all there.".to_owned(),
                        segments => format!(
                            "{} not there.",
                            plural(segments, "segment of the logs is", "segments of the logs are")
                        ),
                    }
                ),
            )
            .count(loss.total())
            .with("sent", json!(text(loss.messages[0])))
            .with("received", json!(text(loss.messages[1])))
            .with("segments", json!(text(loss.segments))),
        );
    }
}

fn exclusions(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    // Counted from the events, so only once the index has read them all.
    if inputs.index.behind() {
        return;
    }
    for (kind, count) in inputs.exclusions {
        causes.push(
            Cause::new(
                "capture_exclusion",
                Certainty::Exclusion,
                format!(
                    "{} {} counted instead of recorded, on purpose; the count is kept. This is a named exclusion, not a loss.",
                    plural(*count, kind.one, kind.many),
                    if *count == 1 { "was" } else { "were" }
                ),
            )
            .count(*count)
            .with("kind", json!(kind.many)),
        );
    }
    let Unattributed { blocks, lists } = inputs.unattributed;
    if blocks > 0 || lists > 0 {
        causes.push(
            Cause::new(
                "network_headers_unattributed",
                Certainty::Loss,
                format!(
                    "{} and {} arrived for requests the capture no longer tracked (ended, or past 4,096 in flight), so they are on no request and not stored.",
                    plural(blocks, "network header block", "network header blocks"),
                    plural(lists, "cookie list", "cookie lists")
                ),
            )
            .count(blocks.saturating_add(lists))
            .with("header_blocks", json!(text(blocks)))
            .with("cookie_lists", json!(text(lists))),
        );
    }
    if !inputs.left_out.is_empty() {
        let total = inputs
            .left_out
            .iter()
            .fold(0u64, |sum, (_, count)| sum.saturating_add(*count));
        let (reasons, omitted) = listed(
            inputs
                .left_out
                .iter()
                .map(|(reason, count)| json!({"reason": reason, "count": text(*count)}))
                .collect(),
        );
        causes.push(
            Cause::new(
                "buffers_left_out",
                Certainty::Exclusion,
                "Buffers the capture leaves out on purpose were counted, not stored. This is a named exclusion, not a loss.",
            )
            .count(total)
            .with("reasons", reasons)
            .with("reasons_omitted", json!(text(omitted))),
        );
    }
    let failed = inputs.failures;
    if !failed.is_empty() {
        let total = failed
            .iter()
            .fold(0u64, |sum, (_, count)| sum.saturating_add(*count));
        let (reasons, omitted) = listed(
            failed
                .iter()
                .map(|(reason, count)| json!({"reason": reason, "count": text(*count)}))
                .collect(),
        );
        causes.push(
            Cause::new(
                "artifact_capture_failed",
                Certainty::Loss,
                format!(
                    "{} failed, so those bytes are not stored. The record of each failure is in the event store.",
                    plural(total, "artifact capture", "artifact captures")
                ),
            )
            .count(total)
            .with("reasons", reasons)
            .with("reasons_omitted", json!(text(omitted))),
        );
    }
    let WorkerAnswers {
        unrecorded,
        races,
        content,
    } = inputs.worker_answers;
    if unrecorded > 0 {
        let answers = plural(
            unrecorded,
            "request was answered by a service worker, and that answer is",
            "requests were answered by a service worker, and those answers are",
        );
        causes.push(
            Cause::new(
                "worker_answers_not_recorded",
                if content {
                    Certainty::Loss
                } else {
                    Certainty::Unproven
                },
                if content {
                    format!("{answers} not recorded: the headers and the body or script text the page received are not in this session.")
                } else {
                    format!("{answers} not recorded, so a script's text among them, which every session keeps, would be missing without a record.")
                },
            )
            .count(unrecorded),
        );
    }
    if races > 0 {
        causes.push(
            Cause::new(
                "worker_race_undecided",
                Certainty::Unproven,
                format!(
                    "{} the network as well as a service worker, and the records do not say which of them answered the page. What the network answered is recorded; an answer of the worker would not be.",
                    plural(races, "request asked", "requests asked")
                ),
            )
            .count(races),
        );
    }
    if inputs.unanswered > 0 {
        causes.push(
            Cause::new(
                "artifact_answers_missing",
                Certainty::Unproven,
                format!(
                    "The artifact receiver had not answered {} when the capture ended, and the list of stored artifacts could not be compared yet, so whether those bytes are stored is not known.",
                    plural(inputs.unanswered, "transfer", "transfers")
                ),
            )
            .count(inputs.unanswered),
        );
    }
    for (category, reason, count) in inputs.content {
        causes.push(
            Cause::new(
                "request_content_not_retained",
                Certainty::Loss,
                if *count == 1 {
                    format!("1 {category} was not retained ({reason}); its request is recorded without the content.")
                } else {
                    format!("{count} of kind {category} were not retained ({reason}); their requests are recorded without the content.")
                },
            )
            .count(*count)
            .with("category", json!(category))
            .with("reason", json!(reason)),
        );
    }
    let urls = inputs.data_urls;
    if urls.left_out() > 0 {
        causes.push(
            Cause::new(
                "long_data_urls",
                Certainty::Exclusion,
                long_data_url_meaning(urls),
            )
            .count(urls.left_out()),
        );
    }
    if urls.asked_by_script > 0 {
        causes.push(
            Cause::new(
                "script_data_urls",
                Certainty::Unproven,
                script_data_url_meaning(urls.asked_by_script),
            )
            .count(urls.asked_by_script),
        );
    }
}

/// Requests that were still running when the capture ended: all that arrived is
/// stored, and nothing in the session says whether that was the whole answer.
fn open_requests(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let count = inputs.open_requests;
    if count == 0 || inputs.index.behind() {
        return;
    }
    causes.push(
        Cause::new(
            "requests_without_end",
            Certainty::Exclusion,
            format!(
                "{} no end when the capture ended, so what is stored of {} may be only the start. Everything that had arrived is here. This is a named exclusion, not a loss.",
                plural(count, "request had", "requests had"),
                if count == 1 { "its answer" } else { "their answers" }
            ),
        )
        .count(count),
    );
}

/// What the store's own totals say was lost, whatever the stop records say.
fn stored_losses(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let totals = inputs.totals;
    if let Some(error) = &inputs.index.stopped {
        causes.push(
            Cause::new(
                "store_unreadable",
                Certainty::Loss,
                format!(
                    "The event store cannot be read past byte {}: {error}. Records after it are not counted in this verdict.",
                    inputs.index.indexed_to
                ),
            )
            .with("indexed_to", json!(text(inputs.index.indexed_to))),
        );
    } else if inputs.index.behind() {
        causes.push(
            Cause::new(
                "index_behind",
                Certainty::Unproven,
                format!(
                    "The event index covers {} of {} bytes of the store, so nothing computed from the events is reported until it has read the rest: the end records and the records their counts need may be in the part not read. Only what the session's files say is below. Ask again in a moment.",
                    text(inputs.index.indexed_to),
                    text(inputs.index.file_end)
                ),
            )
            .with("indexed_to", json!(text(inputs.index.indexed_to)))
            .with("file_end", json!(text(inputs.index.file_end))),
        );
        return;
    }
    if totals.malformed_lines > 0 {
        causes.push(
            Cause::new(
                "malformed_records",
                Certainty::Loss,
                format!(
                    "{} and not counted as evidence: {}.",
                    plural(
                        totals.malformed_lines,
                        "line of the event store is not a valid event",
                        "lines of the event store are not valid events"
                    ),
                    totals.unreadable.places()
                ),
            )
            .count(totals.malformed_lines),
        );
    }
    if totals.duplicate_identities > 0 {
        causes.push(
            Cause::new(
                "duplicate_event_identity",
                Certainty::Unproven,
                format!(
                    "{} a session, process and sequence number an earlier record already held. Either a line was written twice, or a second process took the process id of one that ended and numbered its records from 1 again; nothing in a record tells the two apart, so neither stream's counts can be trusted.",
                    plural(totals.duplicate_identities, "record carries", "records carry")
                ),
            )
            .count(totals.duplicate_identities),
        );
    }
    if totals.queue_drops_saturated || totals.sequence_gaps_saturated {
        causes.push(Cause::new(
            "counters_saturated",
            Certainty::Unproven,
            "A drop or gap counter reached its limit, so the totals are a floor and the real loss is not known.",
        ));
    }
    let reported_drops: u64 = inputs
        .ends
        .reported
        .iter()
        .flat_map(ReportedStream::effective)
        .fold(0, |sum, span| sum.saturating_add(span.end.drops));
    let drops = totals.queue_drops.max(reported_drops);
    if drops > 0 {
        let (processes, omitted) = listed(
            inputs
                .ends
                .reported
                .iter()
                .filter_map(|stream| {
                    let count = stream
                        .effective()
                        .fold(0u64, |sum, span| sum.saturating_add(span.end.drops));
                    (count > 0).then(|| {
                        json!({"session_id": text(stream.session), "process_id": stream.process,
                            "count": text(count)})
                    })
                })
                .collect(),
        );
        causes.push(
            Cause::new(
                "queue_drops",
                Certainty::Loss,
                format!(
                    "{} missing from this store: dropped because a queue was full. The drop markers in the store say where.",
                    plural(drops, "event is", "events are")
                ),
            )
            .count(drops)
            .with("streams", processes)
            .with("streams_omitted", json!(text(omitted))),
        );
    }
    // A recording's own gap events are one cause with its report's reasons
    // (recording::assess), not a second loss under another name.
    let in_recording = recording::mode(inputs.files).is_some();
    for gap in &totals.named_gaps {
        if in_recording && recording::is_recording_gap(gap) {
            continue;
        }
        causes.push(gaps::cause(gap, &totals.refused_executions));
    }
    let refused: u64 = totals
        .broker_refusals
        .iter()
        .fold(0, |sum, refusal| sum.saturating_add(refusal.count));
    if refused > 0 {
        let (reasons, omitted) = listed(
            totals
                .broker_refusals
                .iter()
                .map(|refusal| {
                    json!({"category": refusal.category, "reason": refusal.reason,
                        "count": text(refusal.count)})
                })
                .collect(),
        );
        causes.push(
            Cause::new(
                "broker_refusals",
                Certainty::Loss,
                format!(
                    "The broker refused {} at validation; only a broker_refusal record stands in for each.",
                    plural(refused, "record", "records")
                ),
            )
            .count(refused)
            .with("reasons", reasons)
            .with("reasons_omitted", json!(text(omitted))),
        );
    }
}

/// The verdict and its causes, in the answer's shape.
pub fn assess(inputs: &Inputs<'_>) -> Value {
    let mut causes = Vec::new();
    let broker = broker::assess(inputs, &mut causes);
    stored_losses(inputs, &mut causes);
    let streams = streams::assess(inputs, &broker, &mut causes);
    let receiver = receiver::assess(inputs, &mut causes);
    let (mut recorded, recording_qualifier) = recording::assess(inputs, &broker, &mut causes);
    let read_back = if recording::mode(inputs.files).is_some() && !broker.live(inputs.files) {
        recorded["files"] = recording_files::assess(inputs, &mut causes);
        recording_files::qualifier(&inputs.files.recording_files)
    } else {
        None
    };
    derived_stores::assess(inputs, broker.ending, &mut causes);
    exclusions(inputs, &mut causes);
    // While it runs, its next record may be the end.
    if !broker.live(inputs.files) {
        open_requests(inputs, &mut causes);
    }
    connections(inputs, &mut causes);
    broker::configuration(inputs, &mut causes);
    if !inputs.index.present && !causes.iter().any(|cause| cause.code == "store_missing") {
        causes.push(no_event_store());
    }
    causes.sort_by_key(|cause| (cause.certainty, cause.code));
    let count = |certainty| {
        causes
            .iter()
            .filter(|cause| cause.certainty == certainty)
            .count()
    };
    // Three words, so a session that lost something is told apart from one
    // that cannot show it lost nothing: `incomplete` is for evidence proven
    // absent, `unproven` for a record the verdict needed that is not there.
    let verdict = if count(Certainty::Loss) > 0 {
        "incomplete"
    } else if count(Certainty::Unproven) > 0 {
        "unproven"
    } else if causes.is_empty() {
        "complete"
    } else {
        "complete_with_named_exclusions"
    };
    // A verdict that holds while the stored files were only looked at, not
    // read back, says so beside the word.
    let qualifier = matches!(verdict, "complete" | "complete_with_named_exclusions")
        .then(|| {
            let held: Vec<&str> = [
                inputs.files.artifact_store.qualifier(),
                recording_qualifier,
                read_back.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect();
            (!held.is_empty()).then(|| held.join("; "))
        })
        .flatten();
    json!({
        "protocol_version": 1,
        "schema": SCHEMA,
        "verdict": verdict,
        "qualifier": qualifier,
        "capture": broker.state_name(),
        "summary": {
            "losses": count(Certainty::Loss).to_string(),
            "unproven": count(Certainty::Unproven).to_string(),
            "exclusions": count(Certainty::Exclusion).to_string(),
        },
        "causes": causes.iter().map(Cause::json).collect::<Vec<_>>(),
        "streams": streams,
        "broker": broker.json(),
        "receiver": receiver,
        "recording": recorded,
        "sources": sources(inputs.files),
    })
}

/// A compact form for the session summary: the verdict, the codes that decide
/// it and where the whole answer is.
pub fn digest(full: &Value) -> Value {
    let codes = |certainty: &str| -> Vec<Value> {
        let mut seen = Vec::new();
        for cause in full["causes"].as_array().into_iter().flatten() {
            if cause["certainty"] == certainty && !seen.contains(&cause["code"]) {
                seen.push(cause["code"].clone());
            }
        }
        seen
    };
    json!({
        "verdict": full["verdict"],
        "qualifier": full["qualifier"],
        "capture": full["capture"],
        "losses": codes("loss"),
        "unproven": codes("unproven"),
        "exclusions": codes("exclusion"),
        "read": "get_session_completeness",
    })
}

fn source(record: &files::Record) -> Value {
    match record {
        files::Record::Absent => json!({"state": "absent"}),
        files::Record::Unreadable(why) => json!({"state": "unreadable", "reason": why}),
        files::Record::Present(_) => json!({"state": "present"}),
    }
}

fn sources(files: &Files) -> Value {
    json!({
        "broker_stop": source(&files.broker_stop),
        "receiver_stop": source(&files.receiver_stop),
        "configuration": source(&files.configuration),
        "recording_report": recording::source(&files.recording.report),
        "clear_journal": match &files.clears {
            None => json!({"state": "absent"}),
            Some(clears) => json!({"state": "present", "clears": text(clears.clears),
                "events_bytes": text(clears.event_bytes), "damaged": clears.damaged}),
        },
    })
}

/// The answer for a session with no event store and no record of one.
pub fn no_store() -> Value {
    json!({
        "protocol_version": 1,
        "schema": SCHEMA,
        "verdict": "unproven",
        "qualifier": null,
        "capture": "unknown",
        "summary": {"losses": "0", "unproven": "1", "exclusions": "0"},
        "causes": [no_event_store().json()],
        "streams": {"reported": "0", "unreported": "0", "listed": [], "omitted": "0"},
    })
}

fn no_event_store() -> Cause {
    Cause::new(
        "no_event_store",
        Certainty::Unproven,
        "There is no event store for this session, so nothing can be shown complete.",
    )
}
