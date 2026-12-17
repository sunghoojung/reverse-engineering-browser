//! The artifact receiver's stop record and what it left in the store.
use super::stop_schema::{self, RECEIVER_RUNNING, RECEIVER_STOPPED};
use super::{Cause, Certainty, Inputs, files::Record, plural, text};
use serde_json::{Value, json};

/// A counter of a record that passed `stop_schema`, which holds every one of
/// them as a whole number.
fn number(record: &Value, group: &str, name: &str) -> u64 {
    record[group][name].as_u64().unwrap_or(0)
}

pub(super) fn assess(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) -> Value {
    let files = inputs.files;
    // A session that never started a receiver has nothing to account for.
    let expected = match &files.configuration {
        Record::Present(configuration) => configuration["artifact_receiver"] != false,
        _ => true,
    };
    if !expected {
        return json!({"state": "not_used"});
    }
    if files.receiver_active == Some(true) {
        causes.push(Cause::new(
            "receiver_running",
            Certainty::Unproven,
            "The artifact receiver is still running, so its final counts do not exist yet.",
        ));
        return json!({"state": "running"});
    }
    let record = match &files.receiver_stop {
        Record::Absent => {
            causes.push(Cause::new(
                "receiver_stop_missing",
                Certainty::Unproven,
                "The artifact receiver left no stop record. This session was recorded before stop records existed, or its receiver was killed before it could create one, so the streams it held and its final sync are not known.",
            ));
            return json!({"state": "unknown"});
        }
        Record::Unreadable(why) => {
            causes.push(Cause::new(
                "receiver_stop_unreadable",
                Certainty::Unproven,
                format!("The artifact receiver's stop record cannot be used: {why}."),
            ));
            return json!({"state": "unknown"});
        }
        Record::Present(record) if record["schema"] == "reb-receiver-stop-v1" => record,
        Record::Present(_) => {
            causes.push(Cause::new(
                "receiver_stop_unreadable",
                Certainty::Unproven,
                "The artifact receiver's stop record is not a reb-receiver-stop-v1 record.",
            ));
            return json!({"state": "unknown"});
        }
    };
    // A record that lacks a group or a field, or holds one of the wrong type,
    // is not read for its numbers: a missing count is never zero.
    let running = record["state"] == "running";
    let fields = match record["state"].as_str() {
        Some("running") => RECEIVER_RUNNING,
        Some("stopped" | "failed") => RECEIVER_STOPPED,
        _ => &[],
    };
    let shape = if fields.is_empty() {
        vec!["state is not one a receiver writes".to_owned()]
    } else {
        stop_schema::problems(record, fields)
    };
    if !shape.is_empty() {
        causes.push(
            Cause::new(
                "receiver_stop_invalid",
                Certainty::Unproven,
                format!(
                    "The artifact receiver's stop record is not whole ({}), so the counts it should hold cannot be trusted and none of them is read as zero.",
                    stop_schema::describe(&shape)
                ),
            )
            .with("problems", json!(shape)),
        );
        return json!({"state": record["state"], "valid": false});
    }
    let summary = if running {
        json!({"state": "running", "recovery": record["recovery"]})
    } else {
        json!({
            "state": record["state"], "clean": record["clean"], "reason": record["reason"],
            "streams": record["streams"], "artifacts": record["artifacts"],
            "refusals": record["refusals"], "recovery": record["recovery"],
            "durability": record["durability"],
        })
    };
    if running {
        causes.push(Cause::new(
            "receiver_not_stopped",
            Certainty::Unproven,
            "The artifact receiver's stop record still says it was running, and nothing holds its lock. It was killed instead of stopping, so streams it held open may be lost and its final sync is not known.",
        ));
    } else if record["clean"] != true {
        causes.push(Cause::new(
            "receiver_stopped_unclean",
            Certainty::Unproven,
            format!(
                "The artifact receiver stopped abnormally ({}).",
                record["reason"].as_str().unwrap_or("unknown")
            ),
        ));
    } else if record["durability"]["synced"] != true {
        causes.push(Cause::new(
            "receiver_sync_failed",
            Certainty::Unproven,
            "The artifact receiver could not confirm that its manifest and blobs reached the disk.",
        ));
    }
    let streams = |name| number(record, "streams", name);
    let interrupted = streams("abandoned")
        .saturating_add(streams("open_at_stop"))
        .saturating_add(streams("dropped_after_refusal"));
    // A killed receiver leaves its half-written streams on disk; a stopped
    // one removed them and counted them.
    let lost = interrupted.max(if running { files.partial_streams } else { 0 });
    if lost > 0 {
        causes.push(
            Cause::new(
                "artifact_streams_lost",
                Certainty::Loss,
                format!(
                    "{} the receiver was part-way through never finished, so those artifacts are not stored. Their events say what they were.",
                    plural(lost, "stream", "streams")
                ),
            )
            .count(lost),
        );
    }
    if streams("aborted") > 0 {
        causes.push(
            Cause::new(
                "artifact_streams_aborted",
                Certainty::Loss,
                format!(
                    "{} were aborted by the sender before they finished, so those artifacts are not stored.",
                    plural(streams("aborted"), "stream", "streams")
                ),
            )
            .count(streams("aborted")),
        );
    }
    let refusal = |name| number(record, "refusals", name);
    let refused = refusal("invalid")
        .saturating_add(refusal("conflicts"))
        .saturating_add(refusal("io_errors"))
        .saturating_add(refusal("disk_reserve"));
    if refused > 0 {
        causes.push(
            Cause::new(
                "artifacts_refused",
                Certainty::Loss,
                format!(
                    "The artifact receiver refused {} (invalid {}, conflicts {}, write errors {}, disk reserve {}), so those artifacts are not stored.",
                    plural(refused, "artifact", "artifacts"),
                    text(refusal("invalid")),
                    text(refusal("conflicts")),
                    text(refusal("io_errors")),
                    text(refusal("disk_reserve")),
                ),
            )
            .count(refused),
        );
    }
    if refusal("sensitive_rejected") > 0 {
        causes.push(
            Cause::new(
                "sensitive_artifacts_withheld",
                Certainty::Exclusion,
                format!(
                    "{} were withheld on purpose because they hold credentials or secrets (SAFETY.md). This is a named exclusion, not a loss.",
                    plural(refusal("sensitive_rejected"), "artifact", "artifacts")
                ),
            )
            .count(refusal("sensitive_rejected")),
        );
    }
    let recovered = number(record, "recovery", "removed_stream_files");
    if recovered > 0 {
        causes.push(
            Cause::new(
                "earlier_receiver_streams_lost",
                Certainty::Loss,
                format!(
                    "{} left by an earlier receiver that was killed were removed when this one started; those artifacts are not stored.",
                    plural(recovered, "half-written stream", "half-written streams")
                ),
            )
            .count(recovered),
        );
    }
    let killed = number(record, "recovery", "earlier_runs_killed");
    if killed > 0 {
        causes.push(
            Cause::new(
                "earlier_receiver_killed",
                Certainty::Unproven,
                format!(
                    "{} of this session was killed instead of stopping, so what it accepted and refused before it died was never reported.",
                    plural(killed, "earlier artifact receiver", "earlier artifact receivers")
                ),
            )
            .count(killed),
        );
    }
    summary
}
