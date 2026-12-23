//! What the event broker's stop record, the launcher's configuration and the
//! store's own size say about how the capture ended.
use super::stop_schema::{
    self, BROKER_NAMED_GAPS, BROKER_SCHEMA, BROKER_SCHEMA_V1, BROKER_STOPPED,
};
use super::{Cause, Certainty, Inputs, files::Record, plural, text};
use serde_json::{Value, json};

/// How the capture ended, as the folder shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    /// A writer holds the session's lock, so counts are not final.
    Live,
    /// The broker's stop record says it stopped cleanly.
    Clean,
    /// It stopped and says something went wrong, or it never stopped.
    Unclean,
    /// There is no record of how it stopped.
    Unknown,
}

pub(super) struct BrokerView {
    pub(super) ending: Ending,
    /// The browser was still connected when the broker stopped, so it had no
    /// way to send its final counts.
    pub(super) browser_connected_at_stop: bool,
    /// What the broker says it stored: `capture_stream_end` records it
    /// accepted and the bytes it wrote. None when its record cannot be used.
    pub(super) stream_ends: Option<u64>,
    pub(super) events_bytes: Option<u64>,
    /// Capture was stopped (or its deadline passed) with the browser still
    /// connected, by design, so the streams it had open could not report.
    pub(super) left_running: bool,
    /// Records the broker's category mask turned away, which took a sequence
    /// number in the browser's stream and so show there as numbers not stored.
    pub(super) category_rejected: u64,
    stop: Value,
}

impl BrokerView {
    pub(super) fn state_name(&self) -> &'static str {
        match self.ending {
            Ending::Live => "live",
            Ending::Clean => "ended_clean",
            Ending::Unclean => "ended_unclean",
            Ending::Unknown => "unknown",
        }
    }

    pub(super) fn json(&self) -> Value {
        self.stop.clone()
    }

    /// Whether the session or its recorder still writes, so its files are not
    /// final.
    pub(super) fn live(&self, files: &super::Files) -> bool {
        self.ending == Ending::Live || files.recording.recorder_active == Some(true)
    }
}

/// A counter of a record that passed `stop_schema`, which holds every one of
/// them as a whole number. The fallback is never reached for such a record; it
/// is there so a counter the schema does not list cannot panic.
fn counter(record: &Value, group: &str, name: &str) -> u64 {
    record[group][name].as_u64().unwrap_or(0)
}

pub(super) fn assess(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) -> BrokerView {
    let files = inputs.files;
    let mut view = BrokerView {
        ending: Ending::Unknown,
        browser_connected_at_stop: false,
        stream_ends: None,
        events_bytes: None,
        left_running: false,
        category_rejected: 0,
        stop: json!({"state": "unknown"}),
    };
    if inputs.broker_connected || files.broker_active == Some(true) {
        causes.push(Cause::new(
            "capture_running",
            Certainty::Unproven,
            "The capture is still running. Final counts exist only after the broker and the browser stop, so nothing can be shown complete yet.",
        ));
        view.ending = Ending::Live;
        view.stop = json!({"state": "running"});
        return view;
    }
    let record = match &files.broker_stop {
        Record::Absent => {
            causes.push(Cause::new(
                "broker_stop_missing",
                Certainty::Unproven,
                "The event broker left no stop record. This session was recorded before stop records existed, or its broker was killed before it could create one, so its final counts and sync are not known.",
            ));
            return view;
        }
        Record::Unreadable(why) => {
            causes.push(Cause::new(
                "broker_stop_unreadable",
                Certainty::Unproven,
                format!("The event broker's stop record cannot be used: {why}."),
            ));
            return view;
        }
        Record::Present(record) => record,
    };
    let counts_named_gaps = record["schema"] == BROKER_SCHEMA;
    if !counts_named_gaps && record["schema"] != BROKER_SCHEMA_V1 {
        causes.push(Cause::new(
            "broker_stop_unreadable",
            Certainty::Unproven,
            "The event broker's stop record is not a reb-broker-stop-v1 or reb-broker-stop-v2 record.",
        ));
        return view;
    }
    match record["state"].as_str() {
        Some("running") => {
            view.stop = json!({"state": "running"});
            causes.push(Cause::new(
                "broker_not_stopped",
                Certainty::Unproven,
                "The event broker's stop record still says it was running, and nothing holds the session's lock. The broker was killed (SIGKILL, a crash or a power loss) instead of stopping, so its last records, final counts and sync are not known.",
            ));
            view.ending = Ending::Unclean;
            return view;
        }
        Some("stopped" | "failed") => {}
        _ => {
            causes.push(Cause::new(
                "broker_stop_invalid",
                Certainty::Unproven,
                "The event broker's stop record has no state a broker writes, so its counts are not read.",
            ));
            view.ending = Ending::Unclean;
            return view;
        }
    }
    // A record that lacks a group or a field, or holds one of the wrong type,
    // is not read for its numbers: a missing count is never zero.
    let mut shape = stop_schema::problems(record, BROKER_STOPPED);
    if counts_named_gaps && record["counters"].is_object() {
        shape.extend(stop_schema::problems(record, BROKER_NAMED_GAPS));
    }
    if !shape.is_empty() {
        view.stop = json!({"state": record["state"], "valid": false});
        causes.push(
            Cause::new(
                "broker_stop_invalid",
                Certainty::Unproven,
                format!(
                    "The event broker's stop record is not whole ({}), so the counts it should hold cannot be trusted and none of them is read as zero.",
                    stop_schema::describe(&shape)
                ),
            )
            .with("problems", json!(shape)),
        );
        view.ending = Ending::Unclean;
        return view;
    }
    view.stop = json!({
        "state": record["state"], "clean": record["clean"], "reason": record["reason"],
        "mode": record["mode"], "browser_connected": record["browser_connected"],
        "connection": record["connection"],
        "events_lines": record["stores"]["events_lines"],
        "events_bytes": record["stores"]["events_bytes"],
        "counters": record["counters"],
        "durability": record["durability"],
        "drain": record["drain"],
    });
    view.stream_ends = record["counters"]["stream_ends"].as_u64();
    view.category_rejected = counter(record, "counters", "category_rejected");
    view.events_bytes = record["stores"]["events_bytes"].as_u64();
    view.browser_connected_at_stop = record["browser_connected"] == true
        && matches!(
            record["reason"].as_str(),
            Some("stop_signal" | "session_expired")
        );
    let reason = record["reason"].as_str().unwrap_or("unknown");
    let detail = record["detail"].as_str().unwrap_or("");
    view.ending = if record["clean"] == true && record["state"] == "stopped" {
        Ending::Clean
    } else {
        Ending::Unclean
    };
    if reason == "store_write_error" {
        causes.push(
            Cause::new(
                "store_write_failed",
                Certainty::Loss,
                format!(
                    "A write to the event store failed ({detail}), so the broker stopped. Records after the failure were not stored, and the full disk or lost volume is the cause to look at first."
                ),
            )
            .with("reason", json!(reason)),
        );
    } else if view.ending == Ending::Unclean {
        causes.push(
            Cause::new(
                "broker_stopped_unclean",
                Certainty::Unproven,
                format!(
                    "The event broker stopped abnormally ({reason}{}), so its final counts may be short.",
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!(": {detail}")
                    }
                ),
            )
            .with("reason", json!(reason)),
        );
    }
    if record["durability"]["synced"] != true {
        causes.push(Cause::new(
            "broker_sync_failed",
            Certainty::Unproven,
            "The event broker could not confirm that its last records reached the disk, so a power loss right after the stop could still have lost them.",
        ));
    }
    let partial = counter(record, "drain", "partial_bytes");
    let drain = &record["drain"];
    // A stop that leaves the browser running, or a deadline the browser does
    // not close its streams at, ends capture with the browser still connected
    // on purpose. That is the stop doing what it was asked, so it is named
    // and never read as a drain that failed. A session end waits for the
    // browser to close, and one that does not is unproven.
    let browser_left_running = drain["attempted"] == true
        && drain["completed"] != true
        && drain["browser_open"] == true
        && partial == 0
        && matches!(drain["kind"].as_str(), Some("capture_stop" | "deadline"));
    view.left_running = browser_left_running;
    if browser_left_running {
        let deadline = drain["kind"] == "deadline";
        causes.push(
            Cause::new(
                "browser_running_at_stop",
                Certainty::Exclusion,
                format!(
                    "{} while the browser kept running, so nothing it sent afterwards is in this session, and a process that stored nothing is not listed anywhere in this answer{}. This is a named exclusion, not a loss.",
                    if deadline {
                        "The session's deadline passed and the broker stopped"
                    } else {
                        "Capture was stopped"
                    },
                    if deadline {
                        "; the streams it left open did not report their final counts"
                    } else {
                        ""
                    }
                ),
            )
            .with("kind", drain["kind"].clone())
            .with("stream_ends_read", drain["stream_ends"].clone()),
        );
    } else if drain["attempted"] == true && drain["completed"] != true {
        causes.push(
            Cause::new(
                "broker_drain_incomplete",
                Certainty::Unproven,
                format!(
                    "The broker stopped reading its socket before the browser closed it, with {} drained{}, so records the browser sent last, its stream end records among them, may never have been read.",
                    plural(counter(record, "drain", "records"), "record", "records"),
                    if partial > 0 {
                        format!(" and {} of a record cut short", plural(partial, "byte", "bytes"))
                    } else {
                        String::new()
                    }
                ),
            )
            .with("partial_bytes", json!(text(partial))),
        );
    } else if partial > 0 {
        causes.push(
            Cause::new(
                "broker_partial_record",
                Certainty::Loss,
                format!(
                    "The broker's connection ended with {} of a record that never completed, so that record is lost.",
                    plural(partial, "byte", "bytes")
                ),
            )
            .count(1),
        );
    }
    let received = counter(record, "connection", "records_received");
    if record["connection"]["authenticated"] == true && received == 0 {
        causes.push(Cause::new(
            "connection_delivered_nothing",
            Certainty::Unproven,
            "A browser connected and authenticated but the broker read no record from it. Its streams have neither an event nor an end record in the store, so nothing in the store shows what it recorded.",
        ));
    }
    // An older broker counted every named gap as a drop too.
    let named_in_drops = if counts_named_gaps {
        0
    } else {
        inputs.totals.named_gaps.iter().map(|gap| gap.count).sum()
    };
    counters(record, named_in_drops, causes);
    connection_accounting(record, causes);
    session(record, inputs, causes);
    size(record, inputs, causes);
    view
}

/// What the connection delivered against what the broker did with it. Each
/// record read from a browser is accepted, refused at validation, rejected for
/// its category or expired, so the four counters add up to the records read;
/// the one way to fall short is an ending that stopped in the middle of a
/// batch, which names itself.
fn connection_accounting(record: &Value, causes: &mut Vec<Cause>) {
    if record["mode"] != "socket" {
        return;
    }
    let read = counter(record, "connection", "records_received");
    let handled = ["accepted", "invalid", "category_rejected", "expired"]
        .iter()
        .fold(0u64, |sum, name| {
            sum.saturating_add(counter(record, "counters", name))
        });
    let cut_short = matches!(
        record["reason"].as_str(),
        Some("session_mismatch" | "store_write_error")
    );
    if read > handled && !cut_short {
        causes.push(
            Cause::new(
                "broker_records_unaccounted",
                Certainty::Loss,
                format!(
                    "The broker read {} from the browser and its counters account for {}, so {} neither stored nor counted as refused.",
                    plural(read, "record", "records"),
                    text(handled),
                    plural(read - handled, "record was", "records were")
                ),
            )
            .count(read - handled)
            .with("records_received", json!(text(read)))
            .with("records_counted", json!(text(handled))),
        );
    } else if handled > read {
        causes.push(
            Cause::new(
                "broker_counters_exceed_records",
                Certainty::Unproven,
                format!(
                    "The broker's counters account for {} and it says it read {}, so the two cannot both be true and neither can be relied on.",
                    plural(handled, "record", "records"),
                    text(read)
                ),
            )
            .count(handled - read)
            .with("records_received", json!(text(read)))
            .with("records_counted", json!(text(handled))),
        );
    }
}

/// The stop record must describe this store: every stream the store holds
/// belongs to the session the broker says it recorded. Only a broker on its
/// socket is bound to a session (it refuses another session's records); one
/// reading standard input, which is how the tests and the demo run it, is
/// bound to none and says 0.
fn session(record: &Value, inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    if record["mode"] != "socket" || inputs.index.behind() {
        return;
    }
    let named = record["session_id"].as_str().unwrap_or("");
    let mut stored: Vec<u64> = inputs
        .ends
        .reported
        .iter()
        .map(|stream| stream.session)
        .chain(inputs.ends.unreported.iter().map(|stream| stream.session))
        .collect();
    stored.sort_unstable();
    stored.dedup();
    let foreign: Vec<_> = stored
        .iter()
        .filter(|session| session.to_string() != named)
        .collect();
    if !foreign.is_empty() {
        causes.push(
            Cause::new(
                "stop_record_other_session",
                Certainty::Unproven,
                format!(
                    "The broker's stop record is for session {named}, but the store holds streams of {}. The record does not describe those, so its counts prove nothing about them.",
                    foreign
                        .iter()
                        .take(4)
                        .map(|session| format!("session {session}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .count(foreign.len() as u64)
            .with("session_id", json!(named))
            .with(
                "store_sessions",
                json!(stored.iter().take(16).map(u64::to_string).collect::<Vec<_>>()),
            ),
        );
    }
}

/// `named_in_drops`: how many named gaps the record's `queue_drops` holds.
fn counters(record: &Value, named_in_drops: u64, causes: &mut Vec<Cause>) {
    let expired = counter(record, "counters", "expired");
    if expired > 0 {
        causes.push(
            Cause::new(
                "records_expired",
                Certainty::Loss,
                format!(
                    "{} arrived after the session's deadline and {} not stored.",
                    plural(expired, "record", "records"),
                    if expired == 1 { "was" } else { "were" }
                ),
            )
            .count(expired),
        );
    }
    let rejected = counter(record, "counters", "category_rejected");
    if rejected > 0 {
        causes.push(
            Cause::new(
                "category_mask",
                Certainty::Exclusion,
                format!(
                    "{} to a category this session's category mask leaves out and {} not stored, on purpose. This is a named exclusion, not a loss.",
                    plural(rejected, "record belongs", "records belong"),
                    if rejected == 1 { "was" } else { "were" }
                ),
            )
            .count(rejected),
        );
    }
    // One line for each record it accepts and one for each refusal it stores.
    let accepted = counter(record, "counters", "accepted");
    let written = counter(record, "stores", "events_lines");
    let recorded = counter(record, "counters", "refusals_recorded");
    if accepted.saturating_add(recorded) != written {
        causes.push(
            Cause::new(
                "broker_line_counts_disagree",
                Certainty::Unproven,
                format!(
                    "The broker says it accepted {} and stored {} for refusals, and that it wrote {}, so its own counts cannot all be true and none of them can be relied on.",
                    plural(accepted, "record", "records"),
                    plural(recorded, "refusal record", "refusal records"),
                    plural(written, "line", "lines")
                ),
            )
            .with("accepted", json!(text(accepted)))
            .with("refusals_recorded", json!(text(recorded)))
            .with("events_lines", json!(text(written))),
        );
    }
    let invalid = counter(record, "counters", "invalid");
    if invalid > recorded {
        causes.push(
            Cause::new(
                "refusals_unrecorded",
                Certainty::Loss,
                format!(
                    "The broker refused {} and stored a refusal marker for only {recorded}; the rest left no trace in the store.",
                    plural(invalid, "record", "records")
                ),
            )
            .count(invalid - recorded),
        );
    }
    let drops = counter(record, "counters", "queue_drops").saturating_sub(named_in_drops);
    if drops > 0 {
        causes.push(
            Cause::new(
                "broker_queue_drops",
                Certainty::Loss,
                format!(
                    "The gap markers the broker accepted say a full queue refused {}.",
                    plural(drops, "event", "events")
                ),
            )
            .count(drops),
        );
    }
    if record["counters"]["queue_drops_saturated"] == true
        || record["counters"]["sequence_gaps_saturated"] == true
    {
        causes.push(Cause::new(
            "counters_saturated",
            Certainty::Unproven,
            "A broker counter reached its limit, so the totals are a floor and the real loss is not known.",
        ));
    }
}

/// The store is as long as the broker wrote it, no longer and no shorter.
fn size(record: &Value, inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let Some(recorded) = record["stores"]["events_bytes"].as_u64() else {
        return;
    };
    let Some(actual) = inputs.files.events_bytes else {
        causes.push(Cause::new(
            "store_missing",
            Certainty::Loss,
            format!(
                "The event store events.jsonl is gone. The broker wrote {recorded} bytes into it, and every event of the session was there."
            ),
        ));
        return;
    };
    // The index reads the store as the broker's record names it. One that
    // ends short of those bytes while the file holds them is a stale index,
    // and every count taken from it describes less than the broker wrote.
    let index = inputs.index;
    if index.present
        && index.stopped.is_none()
        && index.caught_up
        && index.file_end <= index.indexed_to
        && index.indexed_to < recorded
        && actual >= recorded
    {
        causes.push(
            Cause::new(
                "index_short_of_stop_record",
                Certainty::Unproven,
                format!(
                    "The event index covers {} bytes and the broker wrote {recorded}, yet the file holds {actual}, so the counts below describe less of the store than the broker wrote.",
                    index.indexed_to
                ),
            )
            .count(recorded - index.indexed_to),
        );
    }
    if actual == recorded && inputs.files.clears.is_none() {
        lines(record, inputs, causes);
    }
    // A clear removed bytes on purpose and says so; its own cause names them.
    if actual < recorded && inputs.files.clears.is_none() {
        causes.push(
            Cause::new(
                "store_truncated",
                Certainty::Loss,
                format!(
                    "The event store holds {} and the broker wrote {recorded}. {} missing, with no clear recorded.",
                    plural(actual, "byte", "bytes"),
                    plural(recorded - actual, "byte is", "bytes are")
                ),
            )
            .count(recorded - actual),
        );
    } else if actual > recorded {
        causes.push(
            Cause::new(
                "store_extended",
                Certainty::Unproven,
                format!(
                    "The event store holds {actual} bytes and the broker's stop record accounts for {recorded}: something wrote to it after the broker stopped, so the stop record's counts do not describe it."
                ),
            )
            .count(actual - recorded),
        );
    }
}

/// The store's lines against the broker's own count of the lines it wrote.
/// The byte count matching does not settle it: a line replaced by another of
/// the same length, or two lines joined and one added, keeps the bytes. Only
/// read once the index has folded the whole store, and only when the bytes
/// agree, because a store of another length is already named for that.
fn lines(record: &Value, inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let index = inputs.index;
    if !(index.present
        && index.stopped.is_none()
        && index.caught_up
        && index.file_end <= index.indexed_to)
    {
        return;
    }
    let written = counter(record, "stores", "events_lines");
    let found = inputs.totals.lines;
    if found < written {
        causes.push(
            Cause::new(
                "store_lines_missing",
                Certainty::Loss,
                format!(
                    "The broker says it wrote {} to the event store and the store holds {}, so {} it wrote are not there.",
                    plural(written, "line", "lines"),
                    text(found),
                    plural(written - found, "line", "lines")
                ),
            )
            .count(written - found)
            .with("lines_written", json!(text(written)))
            .with("lines_found", json!(text(found))),
        );
    } else if found > written {
        causes.push(
            Cause::new(
                "store_lines_extra",
                Certainty::Unproven,
                format!(
                    "The broker says it wrote {} to the event store and the store holds {}, so {}.",
                    plural(written, "line", "lines"),
                    text(found),
                    plural(
                        found - written,
                        "line is not one it wrote and its counts do not describe it",
                        "lines are not ones it wrote and its counts do not describe them"
                    )
                ),
            )
            .count(found - written)
            .with("lines_written", json!(text(written)))
            .with("lines_found", json!(text(found))),
        );
    }
    let recorded = counter(record, "counters", "refusals_recorded");
    let refusals = inputs
        .totals
        .broker_refusals
        .iter()
        .fold(0u64, |sum, refusal| sum.saturating_add(refusal.count));
    if refusals != recorded {
        causes.push(
            Cause::new(
                "refusal_records_differ",
                Certainty::Unproven,
                format!(
                    "The broker says it stored {} for records it refused and the store holds {}, so the store's own account of what was refused does not match the broker's.",
                    plural(recorded, "refusal record", "refusal records"),
                    text(refusals)
                ),
            )
            .count(refusals.abs_diff(recorded))
            .with("recorded", json!(text(recorded)))
            .with("found", json!(text(refusals))),
        );
    }
}

/// The launcher's configuration, a clear, and a torn last record.
pub(super) fn configuration(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let files = inputs.files;
    match &files.configuration {
        Record::Absent => causes.push(Cause::new(
            "configuration_missing",
            Certainty::Unproven,
            "The session folder has no capture configuration, so it cannot be told which captures were switched off on purpose. This session was recorded before configurations were stored, or not through the launcher.",
        )),
        Record::Unreadable(why) => causes.push(Cause::new(
            "configuration_unreadable",
            Certainty::Unproven,
            format!("The capture configuration cannot be used: {why}."),
        )),
        Record::Present(configuration) => disabled(configuration, causes),
    }
    if let Some(clears) = &files.clears {
        causes.push(
            Cause::new(
                "evidence_cleared",
                Certainty::Loss,
                format!(
                    "The evidence was cleared {}{}, removing {} bytes of events before this verdict. What was cleared is not in this session.",
                    plural(clears.clears.max(1), "time", "times"),
                    if clears.damaged { " (the journal is damaged, so this is a floor)" } else { "" },
                    text(clears.event_bytes)
                ),
            )
            .count(clears.clears.max(1))
            .with("events_bytes", json!(text(clears.event_bytes))),
        );
    }
    let index = inputs.index;
    let broker_gone = files.broker_active != Some(true) && !inputs.broker_connected;
    if index.present
        && broker_gone
        && index.stopped.is_none()
        && !index.long_line
        && index.scanned_to >= index.file_end
        && index.file_end > index.indexed_to
    {
        causes.push(
            Cause::new(
                "torn_last_record",
                Certainty::Loss,
                format!(
                    "The event store ends with {} of a record that was never completed, so that record is lost.",
                    plural(index.file_end - index.indexed_to, "byte", "bytes")
                ),
            )
            .count(1),
        );
    }
}

/// The captures that need the browser's own support, by the name `captures`
/// gives them and the name `support` reports them under.
const NEEDS_SUPPORT: &[(&str, &str)] = &[
    ("request_content", "request_content"),
    ("canvas_images", "canvas_images"),
    ("wasm_dispatch", "wasm_dispatch"),
    ("wasm_call_indirect", "wasm_call_indirect"),
    ("request_stacks", "request_stacks"),
    ("promise_stacks", "promise_stacks"),
    ("js_invocation_sites", "js_invocation"),
];

/// Every name the launcher writes under `captures`, `support` and `limits`.
/// A configuration that lacks one does not say whether that capture was on or
/// that limit set, and an empty map would otherwise read as nothing narrowed.
const CAPTURES: &[&str] = &[
    "request_content",
    "canvas_images",
    "wasm_dispatch",
    "wasm_call_indirect",
    "wasm_every_record",
    "request_stacks",
    "promise_stacks",
    "js_invocation_sites",
    "browser_internal",
    "extension_traffic",
];
const SUPPORT: &[&str] = &[
    "request_content",
    "canvas_images",
    "wasm_dispatch",
    "wasm_call_indirect",
    "request_stacks",
    "promise_stacks",
    "js_invocation",
];
const LIMITS: &[&str] = &[
    "wasm_samples_per_function",
    "wasm_samples_per_indirect_site",
    "wasm_function_allow",
    "wasm_function_deny",
    "wasm_module_allowlist_sha256",
    "js_invocation_sites_sha256",
    "artifact_disk_reserve_mib",
];
const SUPPORT_STATES: &[&str] = &["on", "off", "armed", "browser_unsupported", "unknown"];

fn is_version(text: &str) -> bool {
    text.len() <= 64
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// What a configuration lacks or holds in the wrong type, in words. The
/// launcher writes every field with the type below, so each one is required.
fn configuration_problems(configuration: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    if configuration["schema"] != "reb-capture-configuration-v1" {
        problems.push("its schema is not reb-capture-configuration-v1".to_owned());
    }
    for name in [
        "complete_recording",
        "artifact_receiver",
        "category_mask_complete",
        "duration_limited",
    ] {
        if !configuration[name].is_boolean() {
            problems.push(format!("{name} is not true or false"));
        }
    }
    // Configurations written before light recording lack the key: they say no.
    let light = &configuration["light_recording"];
    if !(light.is_null() || light.is_boolean()) {
        problems.push("light_recording is not true or false".to_owned());
    }
    // One written before the launcher named the browser lacks the key, and one
    // whose browser could not be read holds null.
    let version = &configuration["browser_version"];
    if !(version.is_null() || version.as_str().is_some_and(is_version)) {
        problems.push("browser_version is not a version".to_owned());
    }
    if light == true && configuration["complete_recording"] == true {
        problems.push("complete_recording and light_recording are both true".to_owned());
    }
    if !configuration["category_mask"].is_u64() {
        problems.push("category_mask is not a whole number".to_owned());
    } else if let Some(complete) = configuration["category_mask_complete"].as_bool()
        && complete != (configuration["category_mask"] == 4095)
    {
        problems.push("category_mask_complete disagrees with category_mask".to_owned());
    }
    if !(configuration["duration_seconds"].is_null() || configuration["duration_seconds"].is_u64())
    {
        problems.push("duration_seconds is neither a whole number nor null".to_owned());
    }
    let mut group = |name: &str, names: &[&str], valid: &dyn Fn(&Value) -> bool, expects: &str| {
        let Some(map) = configuration[name].as_object() else {
            problems.push(format!("{name} is not an object"));
            return;
        };
        for field in names {
            match map.get(*field) {
                None => problems.push(format!("{name} has no {field}")),
                Some(value) if !valid(value) => {
                    problems.push(format!("{name}.{field} is not {expects}"));
                }
                Some(_) => {}
            }
        }
        for (field, value) in map {
            if !names.contains(&field.as_str()) && !valid(value) {
                problems.push(format!("{name}.{field} is not {expects}"));
            }
        }
    };
    group(
        "captures",
        CAPTURES,
        &|value| value.is_boolean(),
        "true or false",
    );
    group(
        "support",
        SUPPORT,
        &|value| {
            value
                .as_str()
                .is_some_and(|state| SUPPORT_STATES.contains(&state))
        },
        "a support state",
    );
    group(
        "limits",
        LIMITS,
        &|value| value.is_null() || value.is_u64() || value.is_string(),
        "a number, a digest, a list or null",
    );
    problems
}

/// Captures the launcher switched off and the limits it set, which the
/// configuration names. A configuration that does not say is not read as "no
/// limits": an unnamed limit would let a narrowed capture read as complete.
fn disabled(configuration: &Value, causes: &mut Vec<Cause>) {
    let problems = configuration_problems(configuration);
    if !problems.is_empty() {
        causes.push(
            Cause::new(
                "configuration_unreadable",
                Certainty::Unproven,
                format!(
                    "The capture configuration is not one the launcher writes ({}), so it does not say which captures were switched off or limited, and a narrowed capture cannot be told from a whole one.",
                    problems.join("; ")
                ),
            )
            .with("problems", json!(problems)),
        );
        return;
    }
    // A capture the browser has to implement is only recorded if it does.
    // What the browser reported decides: a capture it lacks was asked for and
    // never recorded (a named exclusion), and one whose support the launcher
    // could not confirm is not read as recorded.
    let support = |capture: &str| {
        NEEDS_SUPPORT
            .iter()
            .find(|(name, _)| *name == capture)
            .and_then(|(_, reported)| configuration["support"][*reported].as_str())
    };
    let mut off = Vec::new();
    let mut unsupported = Vec::new();
    let mut unconfirmed = Vec::new();
    if let Some(captures) = configuration["captures"].as_object() {
        for (name, state) in captures {
            let known = NEEDS_SUPPORT.iter().any(|(capture, _)| capture == name);
            if known && support(name) == Some("browser_unsupported") {
                unsupported.push(json!(name));
            } else if *state == false {
                // A complete recording holds every Wasm branch itself, so
                // the samples it did not take leave nothing out.
                let recorded =
                    configuration["complete_recording"] == true && name.starts_with("wasm_");
                if !recorded {
                    off.push(json!(name));
                }
            } else if known && *state == true && !matches!(support(name), Some("on" | "armed")) {
                unconfirmed.push(json!(name));
            }
        }
    }
    if configuration["category_mask_complete"] == false {
        off.push(json!("category_mask"));
    }
    if !unsupported.is_empty() {
        let count = unsupported.len() as u64;
        causes.push(
            Cause::new(
                "captures_unsupported",
                Certainty::Exclusion,
                format!(
                    "{} were asked for but this browser does not implement them, so their evidence was never recorded. This is a named exclusion, not a loss.",
                    plural(count, "capture", "captures")
                ),
            )
            .count(count)
            .with("captures", Value::Array(unsupported)),
        );
    }
    if !unconfirmed.is_empty() {
        let count = unconfirmed.len() as u64;
        causes.push(
            Cause::new(
                "capture_support_unconfirmed",
                Certainty::Unproven,
                format!(
                    "{} were asked for, but the capture configuration does not say the browser implements them, so a browser that lacks them would read the same. Their evidence cannot be shown recorded.",
                    plural(count, "capture", "captures")
                ),
            )
            .count(count)
            .with("captures", Value::Array(unconfirmed)),
        );
    }
    if !off.is_empty() {
        let count = off.len() as u64;
        causes.push(
            Cause::new(
                "captures_disabled",
                Certainty::Exclusion,
                format!(
                    "{} were switched off for this session, so their evidence was never recorded. This is a named exclusion, not a loss.",
                    plural(count, "capture", "captures")
                ),
            )
            .count(count)
            .with("captures", Value::Array(off)),
        );
    }
    let mut limited = Vec::new();
    if let Some(limits) = configuration["limits"].as_object() {
        for (name, value) in limits {
            // The disk reserve refuses artifacts when the disk is nearly full;
            // that is a loss the receiver counts, not a chosen narrowing.
            if name != "artifact_disk_reserve_mib" && !value.is_null() {
                limited.push(json!(name));
            }
        }
    }
    if configuration["duration_limited"] == true {
        limited.push(json!("duration_seconds"));
    }
    if !limited.is_empty() {
        let count = limited.len() as u64;
        causes.push(
            Cause::new(
                "capture_limits",
                Certainty::Exclusion,
                format!(
                    "{} narrowed what this session records (sample counts, function or module lists, the time limit), so evidence outside them was never recorded. This is a named exclusion, not a loss.",
                    plural(count, "limit", "limits")
                ),
            )
            .count(count)
            .with("limits", Value::Array(limited)),
        );
    }
}
