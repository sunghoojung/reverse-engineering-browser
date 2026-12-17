//! The artifact receiver's stop record and what it left in the store.
use super::artifact_store::{Contents, Manifest, Store};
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
    let (mut summary, stop) = stop_record(inputs, expected, causes);
    // The receiver and the broker are one session's two writers. Only on
    // their sockets are they bound to a session: reading standard input they
    // are bound to none and say 0.
    if let (Some(record), Record::Present(broker)) = (stop, &files.broker_stop)
        && record["mode"] == "socket"
        && broker["mode"] == "socket"
        && let (Some(receiver), Some(session)) =
            (record["session_id"].as_str(), broker["session_id"].as_str())
        && receiver != session
    {
        causes.push(Cause::new(
            "stop_records_disagree_on_session",
            Certainty::Unproven,
            format!(
                "The artifact receiver's stop record is for session {receiver} and the broker's is for session {session}, so one of them does not describe this session."
            ),
        ));
    }
    if expected && files.receiver_active != Some(true) {
        let store = &files.artifact_store;
        summary["artifact_store"] = store_summary(store);
        store_causes(store, stop, causes);
    }
    summary
}

/// The receiver's stop record, read for its own causes. It is returned when
/// the receiver stopped and the record holds every field of that kind, so the
/// store can be compared with what the receiver said it held.
fn stop_record<'a>(
    inputs: &'a Inputs<'_>,
    expected: bool,
    causes: &mut Vec<Cause>,
) -> (Value, Option<&'a Value>) {
    let files = inputs.files;
    if !expected {
        return (json!({"state": "not_used"}), None);
    }
    if files.receiver_active == Some(true) {
        causes.push(Cause::new(
            "receiver_running",
            Certainty::Unproven,
            "The artifact receiver is still running, so its final counts do not exist yet.",
        ));
        return (json!({"state": "running"}), None);
    }
    let record = match &files.receiver_stop {
        Record::Absent => {
            causes.push(Cause::new(
                "receiver_stop_missing",
                Certainty::Unproven,
                "The artifact receiver left no stop record. This session was recorded before stop records existed, or its receiver was killed before it could create one, so the streams it held and its final sync are not known.",
            ));
            return (json!({"state": "unknown"}), None);
        }
        Record::Unreadable(why) => {
            causes.push(Cause::new(
                "receiver_stop_unreadable",
                Certainty::Unproven,
                format!("The artifact receiver's stop record cannot be used: {why}."),
            ));
            return (json!({"state": "unknown"}), None);
        }
        Record::Present(record) if record["schema"] == "reb-receiver-stop-v1" => record,
        Record::Present(_) => {
            causes.push(Cause::new(
                "receiver_stop_unreadable",
                Certainty::Unproven,
                "The artifact receiver's stop record is not a reb-receiver-stop-v1 record.",
            ));
            return (json!({"state": "unknown"}), None);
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
        return (json!({"state": record["state"], "valid": false}), None);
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
    (summary, (!running).then_some(record))
}

/// What the store holds, as the answer shows it.
fn store_summary(store: &Store) -> Value {
    let manifest = match &store.manifest {
        Manifest::Absent => json!({"state": "absent"}),
        Manifest::Unreadable(why) => json!({"state": "unreadable", "reason": why}),
        Manifest::Present { bytes } => json!({
            "state": "present", "bytes": text(*bytes),
            "entries": text(store.scan.entries), "damaged_lines": text(store.scan.damaged()),
            "read_to_end": store.scan.done,
        }),
    };
    let contents = match store.contents() {
        Contents::Nothing => json!({"state": "nothing_stored"}),
        Contents::NotChecked => json!({"state": "not_checked"}),
        Contents::Checking { checked, of } => {
            json!({"state": "checking", "checked": text(checked), "of": text(of)})
        }
        Contents::Checked => json!({"state": "checked"}),
        Contents::Mismatch(count) => json!({"state": "mismatch", "mismatched": text(count)}),
    };
    json!({
        "manifest": manifest,
        "blobs": {"missing": text(store.scan.missing), "changed": text(store.scan.changed)},
        "contents": contents,
    })
}

/// Compares the stop record with the store, and reads the store for blobs the
/// manifest names that are not there as named. `stop` is the record of a
/// receiver that stopped; a killed one has none, and only the blobs are read.
fn store_causes(store: &Store, stop: Option<&Value>, causes: &mut Vec<Cause>) {
    let scan = &store.scan;
    let bytes = match &store.manifest {
        Manifest::Unreadable(why) => {
            causes.push(Cause::new(
                "artifact_manifest_unreadable",
                Certainty::Unproven,
                format!("The artifact manifest cannot be read ({why}), so what it holds cannot be compared with what the receiver accepted."),
            ));
            return;
        }
        Manifest::Absent => None,
        Manifest::Present { bytes } => Some(*bytes),
    };
    if let Some(record) = stop {
        let accepted = number(record, "artifacts", "accepted");
        let recorded = number(record, "artifacts", "manifest_bytes");
        let listed = scan.entries.saturating_add(scan.damaged());
        let short_bytes = bytes.unwrap_or(0) < recorded;
        // The count is read only when the manifest was read to its end.
        let short_lines = scan.done && listed < accepted;
        if short_bytes || short_lines {
            let shortfall = recorded.saturating_sub(bytes.unwrap_or(0));
            causes.push(
                Cause::new(
                    "artifact_manifest_short",
                    Certainty::Loss,
                    format!(
                        "The artifact receiver stopped saying it accepted {} and held a manifest of {} bytes; the manifest on disk is {} and lists {}. Artifacts it acknowledged are not in this store.",
                        plural(accepted, "artifact", "artifacts"),
                        text(recorded),
                        match bytes {
                            Some(bytes) => format!("{bytes} bytes"),
                            None => "absent".to_owned(),
                        },
                        plural(listed, "line", "lines"),
                    ),
                )
                .count(accepted.saturating_sub(listed).max(u64::from(short_bytes)))
                .with("manifest_bytes_recorded", json!(text(recorded)))
                .with("manifest_bytes_found", json!(text(bytes.unwrap_or(0))))
                .with("bytes_missing", json!(text(shortfall)))
                .with("accepted", json!(text(accepted)))
                .with("lines_found", json!(text(listed))),
            );
        } else if bytes.unwrap_or(0) > recorded {
            causes.push(
                Cause::new(
                    "artifact_manifest_grown",
                    Certainty::Unproven,
                    format!(
                        "The artifact manifest is {} bytes but the receiver stopped saying it held {}. Something wrote to it after the receiver stopped, so the stop record no longer describes it.",
                        text(bytes.unwrap_or(0)),
                        text(recorded)
                    ),
                )
                .with("manifest_bytes_recorded", json!(text(recorded)))
                .with("manifest_bytes_found", json!(text(bytes.unwrap_or(0)))),
            );
        }
    }
    if scan.damaged() > 0 {
        causes.push(
            Cause::new(
                "artifact_manifest_damaged",
                Certainty::Unproven,
                format!(
                    "{} of the artifact manifest do not read as artifact records ({}), so what they held cannot be checked against the receiver's counts or the blobs.",
                    plural(scan.damaged(), "line", "lines"),
                    scan.first.as_deref().unwrap_or("no detail"),
                ),
            )
            .count(scan.damaged()),
        );
    }
    if !scan.done && bytes.is_some() {
        causes.push(
            Cause::new(
                "artifact_store_unchecked",
                Certainty::Unproven,
                format!(
                    "The artifact store was read to byte {} of {}, so what is past that is not compared with the receiver's counts yet. Ask again in a moment.",
                    text(scan.offset()),
                    text(bytes.unwrap_or(0))
                ),
            )
            .with("read_to", json!(text(scan.offset())))
            .with("manifest_bytes", json!(text(bytes.unwrap_or(0)))),
        );
    }
    if scan.missing > 0 {
        causes.push(
            Cause::new(
                "artifact_blobs_missing",
                Certainty::Loss,
                format!(
                    "{} name a stored file that is not there ({}), so those artifacts cannot be read.",
                    plural(scan.missing, "manifest entry", "manifest entries"),
                    scan.first.as_deref().unwrap_or("no detail"),
                ),
            )
            .count(scan.missing),
        );
    }
    if scan.changed > 0 {
        causes.push(
            Cause::new(
                "artifact_blobs_changed",
                Certainty::Loss,
                format!(
                    "{} name a stored file that is not the size or kind the entry names ({}), so those artifacts are not what was captured.",
                    plural(scan.changed, "manifest entry", "manifest entries"),
                    scan.first.as_deref().unwrap_or("no detail"),
                ),
            )
            .count(scan.changed),
        );
    }
    if let Contents::Mismatch(count) = store.contents() {
        let why = store
            .deep
            .as_ref()
            .and_then(|deep| deep.first.as_deref())
            .unwrap_or("no detail");
        causes.push(
            Cause::new(
                "artifact_blobs_corrupt",
                Certainty::Loss,
                format!(
                    "{} name a stored file whose contents hash to something else than its name ({why}), so those artifacts are not what was captured.",
                    plural(count, "manifest entry", "manifest entries"),
                ),
            )
            .count(count),
        );
    }
}
