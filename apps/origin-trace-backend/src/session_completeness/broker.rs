//! What the event broker's stop record, the launcher's configuration and the
//! store's own size say about how the capture ended.
use super::stop_schema::{self, BROKER_STOPPED};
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
    if record["schema"] != "reb-broker-stop-v1" {
        causes.push(Cause::new(
            "broker_stop_unreadable",
            Certainty::Unproven,
            "The event broker's stop record is not a reb-broker-stop-v1 record.",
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
    let shape = stop_schema::problems(record, BROKER_STOPPED);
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
    if record["drain"]["attempted"] == true && record["drain"]["completed"] != true {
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
    counters(record, causes);
    size(record, inputs, causes);
    view
}

fn counters(record: &Value, causes: &mut Vec<Cause>) {
    let expired = counter(record, "counters", "expired");
    if expired > 0 {
        causes.push(
            Cause::new(
                "records_expired",
                Certainty::Loss,
                format!(
                    "{} records arrived after the session's deadline and were not stored.",
                    text(expired)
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
                    "{} records belong to categories this session's category mask leaves out and were not stored, on purpose. This is a named exclusion, not a loss.",
                    text(rejected)
                ),
            )
            .count(rejected),
        );
    }
    let invalid = counter(record, "counters", "invalid");
    let recorded = counter(record, "counters", "refusals_recorded");
    if invalid > recorded {
        causes.push(
            Cause::new(
                "refusals_unrecorded",
                Certainty::Loss,
                format!(
                    "The broker refused {invalid} records and stored a refusal marker for only {recorded}; the rest left no trace in the store."
                ),
            )
            .count(invalid - recorded),
        );
    }
    let drops = counter(record, "counters", "queue_drops");
    if drops > 0 {
        causes.push(
            Cause::new(
                "broker_queue_drops",
                Certainty::Loss,
                format!(
                    "The broker's own queue refused {} events while it was full.",
                    text(drops)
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
            format!("The event store is gone; the broker wrote {recorded} bytes into it."),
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
    // A clear removed bytes on purpose and says so; its own cause names them.
    if actual < recorded && inputs.files.clears.is_none() {
        causes.push(
            Cause::new(
                "store_truncated",
                Certainty::Loss,
                format!(
                    "The event store holds {actual} bytes and the broker wrote {recorded}. {} are missing, with no clear recorded.",
                    plural(recorded - actual, "byte", "bytes")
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

/// Captures the launcher switched off and the limits it set, which the
/// configuration names. A configuration that does not say is not read as "no
/// limits": an unnamed limit would let a narrowed capture read as complete.
fn disabled(configuration: &Value, causes: &mut Vec<Cause>) {
    let shaped = configuration["schema"] == "reb-capture-configuration-v1"
        && configuration["captures"].is_object()
        && configuration["limits"].is_object()
        && configuration["category_mask_complete"].is_boolean()
        && configuration["duration_limited"].is_boolean();
    if !shaped {
        causes.push(Cause::new(
            "configuration_unreadable",
            Certainty::Unproven,
            "The capture configuration does not say which captures were switched off or limited (it lacks its schema, captures, limits, mask or duration fields), so a narrowed capture cannot be told from a whole one.",
        ));
        return;
    }
    let mut off = Vec::new();
    if let Some(captures) = configuration["captures"].as_object() {
        for (name, state) in captures {
            if *state == false {
                off.push(json!(name));
            }
        }
    }
    if configuration["category_mask_complete"] == false {
        off.push(json!("category_mask"));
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
