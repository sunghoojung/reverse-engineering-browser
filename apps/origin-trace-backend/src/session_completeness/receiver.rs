//! The artifact receiver's stop record and what it left in the store.
use super::artifact_store::{self, Contents, Manifest, Store};
use super::stop_schema::{self, RECEIVER_RUNNING, RECEIVER_STOPPED};
use super::{Cause, Certainty, Inputs, ScriptTexts, files::Record, plural, text};
use serde_json::{Value, json};

/// A counter of a record that passed `stop_schema`, which holds every one of
/// them as a whole number.
fn number(record: &Value, group: &str, name: &str) -> u64 {
    record[group][name].as_u64().unwrap_or(0)
}

pub(super) fn assess(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) -> Value {
    let files = inputs.files;
    // A session that never started a receiver has nothing to account for. A
    // configuration that says so while the folder holds a receiver's stop
    // record or manifest is contradicted by what is on disk, and what is on
    // disk is read.
    let declared_off = matches!(&files.configuration,
        Record::Present(configuration) if configuration["artifact_receiver"] == false);
    let evidence = !matches!(files.receiver_stop, Record::Absent)
        || !matches!(files.artifact_store.manifest, Manifest::Absent);
    if declared_off && evidence {
        causes.push(Cause::new(
            "configuration_contradicts_store",
            Certainty::Unproven,
            "The capture configuration says no artifact receiver ran, but the session folder holds a receiver's stop record or artifact manifest. One of them does not describe this session, so neither is taken as the account of its artifacts.",
        ));
    }
    let expected = !declared_off || evidence;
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
    names(inputs, stop, &mut summary, causes);
    summary
}

/// The aborted streams that lost nothing, as the receiver checked them: empty
/// ones the sender called empty, and ones whose bytes it had already stored. A
/// record from before the receiver checked holds neither count.
fn proven_aborts(record: &Value) -> (u64, u64) {
    let empty = number(record, "streams", "aborted_empty");
    let stored = number(record, "streams", "aborted_stored");
    match empty.checked_add(stored) {
        Some(sum) if sum <= number(record, "streams", "aborted") => (empty, stored),
        _ => (0, 0),
    }
}

fn unproven_aborts(record: &Value) -> u64 {
    let (empty, stored) = proven_aborts(record);
    number(record, "streams", "aborted") - empty - stored
}

/// The unproven aborts the receiver named, for the cause that reports them.
fn named_aborts(record: &Value) -> Vec<Value> {
    record["aborted_streams"]
        .as_array()
        .map(|streams| streams.iter().take(16).cloned().collect())
        .unwrap_or_default()
}

/// The artifacts the events name against the manifest. An event that names an
/// artifact in its header says the browser meant to store it, so an id that no
/// manifest entry holds is an artifact that is not stored, and one thing
/// explains it besides a loss: a failure event of the browser's own that names
/// the id (the browser's account, counted as `artifact_capture_failed`), or
/// the receiver's own counts of what it refused, aborted or never finished, or
/// a lost channel (`artifact_channel_lost`), each of which is a cause of its
/// own. Whatever is left was dropped by something that counted nothing: an
/// artifact connection a receiver did not read before it stopped, a manifest
/// line lost, an acknowledgment the browser never waited for. While the
/// capture runs, transfers are in flight and nothing is compared.
fn names(inputs: &Inputs<'_>, stop: Option<&Value>, summary: &mut Value, causes: &mut Vec<Cause>) {
    let files = inputs.files;
    let Some(names) = inputs.names else {
        return;
    };
    let live = inputs.broker_connected
        || files.broker_active == Some(true)
        || files.receiver_active == Some(true);
    summary["artifact_ids"] = json!({
        "named": text(names.named), "stored": text(names.stored),
        "failed": text(names.failed), "unaccounted": text(names.unaccounted),
        "compared": !live,
    });
    if live || (names.unaccounted == 0 && names.texts == ScriptTexts::default()) {
        return;
    }
    let channel_lost = inputs
        .totals
        .named_gaps
        .iter()
        .any(|gap| gap.reason == "artifact_channel_lost");
    if channel_lost {
        summary["artifact_ids"]["explained_by"] = json!("artifact_channel_lost");
        return;
    }
    texts(names.texts, causes);
    let refused = |name| stop.map_or(0, |record| number(record, "refusals", name));
    let streams = |name| stop.map_or(0, |record| number(record, "streams", name));
    let accounted = [
        refused("invalid"),
        refused("conflicts"),
        refused("io_errors"),
        refused("disk_reserve"),
        refused("sensitive_rejected"),
        streams("abandoned"),
        streams("open_at_stop"),
        streams("dropped_after_refusal"),
        stop.map_or(0, unproven_aborts),
        stop.map_or(0, |record| {
            number(record, "recovery", "removed_stream_files")
        }),
    ]
    .iter()
    .fold(0u64, |sum, count| sum.saturating_add(*count));
    let remaining = names.unaccounted.saturating_sub(accounted);
    if remaining == 0 {
        return;
    }
    causes.push(
        Cause::new(
            "artifact_ids_unaccounted",
            Certainty::Loss,
            format!(
                "{} in no manifest entry, and no failure event or receiver count explains {} (the receiver's own refusals and unfinished streams account for {}), so {}. The lowest ids: {}.",
                plural(
                    remaining,
                    "artifact the events name is",
                    "artifacts the events name are"
                ),
                if remaining == 1 { "it" } else { "them" },
                text(accounted),
                not_stored(remaining),
                names
                    .examples
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
        .count(remaining)
        .with("named", json!(text(names.named)))
        .with("stored", json!(text(names.stored)))
        .with("failed", json!(text(names.failed)))
        .with("unaccounted", json!(text(names.unaccounted)))
        .with("receiver_accounted", json!(text(accounted)))
        .with(
            "examples",
            json!(names.examples.iter().map(u64::to_string).collect::<Vec<_>>()),
        ),
    );
}

/// The script texts the records say were sent, against the stored sources. A
/// record names its text by digest and carries no artifact id, so `names`
/// cannot see one that never arrived: a renderer that exits right after it
/// wrote the record takes the text along, and nobody is left to report it.
fn texts(ScriptTexts { missing, unchecked }: ScriptTexts, causes: &mut Vec<Cause>) {
    if missing > 0 {
        causes.push(
            Cause::new(
                "script_text_missing",
                Certainty::Loss,
                format!(
                    "{} sent to be stored, by the record of the compile, and {} in no stored source. A page that ends right after it compiled a script can take the text along. An artifact_capture_failed cause names the reason of each one the browser saw fail.",
                    plural(missing, "script text was", "script texts were"),
                    if missing == 1 { "is" } else { "are" },
                ),
            )
            .count(missing),
        );
    }
    if unchecked > 0 {
        causes.push(
            Cause::new(
                "script_text_unchecked",
                Certainty::Unproven,
                format!(
                    "{} not looked up in the whole list of stored artifacts, so whether {} stored is not known. script_sources in the session summary says why.",
                    plural(unchecked, "script text was", "script texts were"),
                    if unchecked == 1 { "it is" } else { "they are" },
                ),
            )
            .count(unchecked),
        );
    }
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
            "streams": record["streams"], "aborted_streams": named_aborts(record), "artifacts": record["artifacts"],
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
                    "{} the receiver was part-way through never finished, so {}. The events say what was being stored.",
                    plural(lost, "stream", "streams"),
                    not_stored(lost)
                ),
            )
            .count(lost),
        );
    }
    let unproven = unproven_aborts(record);
    if unproven > 0 {
        let named = named_aborts(record);
        let mut message = if unproven == 1 {
            "1 stream was aborted by the sender before it finished, and nothing shows it held nothing to store, so that artifact is not stored.".to_owned()
        } else {
            format!(
                "{unproven} streams were aborted by the sender before they finished, and nothing shows they held nothing to store, so those artifacts are not stored."
            )
        };
        if let Some(first) = named.first() {
            message.push_str(&format!(
                " The first: a {} of {} bytes, artifact {}, created by event {}.",
                first["kind"].as_str().unwrap_or("?"),
                first["bytes"].as_u64().unwrap_or(0),
                first["artifact_id"].as_str().unwrap_or("?"),
                first["creator_event_id"].as_str().unwrap_or("?"),
            ));
        }
        let mut cause =
            Cause::new("artifact_streams_aborted", Certainty::Loss, message).count(unproven);
        if !named.is_empty() {
            cause = cause.with("streams", Value::Array(named));
        }
        causes.push(cause);
    }
    let (empty, stored) = proven_aborts(record);
    if empty + stored > 0 {
        causes.push(
            Cause::new(
                "artifact_streams_not_needed",
                Certainty::Exclusion,
                format!(
                    "{} closed without publishing on purpose: {} held no bytes and {} held bytes the store already has. The receiver checked each. This is a named exclusion, not a loss.",
                    plural(empty + stored, "stream was", "streams were"),
                    text(empty),
                    text(stored),
                ),
            )
            .count(empty + stored),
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
                    "The artifact receiver refused {} (invalid {}, conflicts {}, write errors {}, disk reserve {}), so {}.",
                    plural(refused, "artifact", "artifacts"),
                    text(refusal("invalid")),
                    text(refusal("conflicts")),
                    text(refusal("io_errors")),
                    text(refusal("disk_reserve")),
                    not_stored(refused),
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
                    "{} credentials or secrets (SAFETY.md). This is a named exclusion, not a loss.",
                    plural(
                        refusal("sensitive_rejected"),
                        "artifact was withheld on purpose because it holds",
                        "artifacts were withheld on purpose because they hold"
                    )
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
                    "An earlier receiver that was killed left {}, removed when this one started; {}.",
                    plural(recovered, "half-written stream", "half-written streams"),
                    not_stored(recovered)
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

fn those(count: u64) -> &'static str {
    if count == 1 {
        "that artifact"
    } else {
        "those artifacts"
    }
}

fn not_stored(count: u64) -> &'static str {
    if count == 1 {
        "that artifact is not stored"
    } else {
        "those artifacts are not stored"
    }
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
    let (damaged, repeated) = (scan.damaged(), scan.repeated);
    if damaged > 0 || repeated > 0 {
        let mut wrong = Vec::new();
        if damaged > 0 {
            wrong.push(plural(
                damaged,
                "line does not read as an artifact record",
                "lines do not read as artifact records",
            ));
        }
        if repeated > 0 {
            wrong.push(plural(
                repeated,
                "line repeats an artifact id",
                "lines repeat an artifact id",
            ));
        }
        causes.push(
            Cause::new(
                "artifact_manifest_damaged",
                Certainty::Unproven,
                format!(
                    "The artifact manifest (manifest.jsonl in the artifact store) is damaged: {} ({}). What such a line held cannot be checked against the receiver's counts or the blobs, and an artifact it names cannot be read by its id. Every other artifact can.",
                    wrong.join(" and "),
                    scan.first_damage.as_deref().unwrap_or("no detail"),
                ),
            )
            .count(damaged + repeated)
            .with("file", json!(artifact_store::MANIFEST_FILE)),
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
                    "{} a stored file that is not there ({}), so {} cannot be read.",
                    plural(
                        scan.missing,
                        "manifest entry names",
                        "manifest entries name"
                    ),
                    scan.first.as_deref().unwrap_or("no detail"),
                    those(scan.missing),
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
                    "{} a stored file that is not the size or kind the entry names ({}), so {} not what was captured.",
                    plural(scan.changed, "manifest entry names", "manifest entries name"),
                    scan.first.as_deref().unwrap_or("no detail"),
                    if scan.changed == 1 { "that artifact is" } else { "those artifacts are" },
                ),
            )
            .count(scan.changed),
        );
    }
    // A blob that looked right to the cheap read and could not be read back
    // when it was asked for: the file is there, so it is not a missing or
    // changed one, and nothing proves its contents either.
    if let Some(deep) = &store.deep {
        let unread = deep
            .changed
            .saturating_add(deep.missing)
            .saturating_sub(scan.changed.saturating_add(scan.missing));
        if unread > 0 {
            causes.push(
                Cause::new(
                    "artifact_blobs_unreadable",
                    Certainty::Unproven,
                    format!(
                        "{} could not be read back to check their contents ({}), so what they hold is not shown to be what was captured. Check the files' permissions and that the volume is mounted.",
                        plural(unread, "stored file", "stored files"),
                        deep.first.as_deref().unwrap_or("no detail"),
                    ),
                )
                .count(unread),
            );
        }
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
                    "{} a stored file whose contents hash to something else than its name ({why}), so {} not what was captured.",
                    plural(count, "manifest entry names", "manifest entries name"),
                    if count == 1 { "that artifact is" } else { "those artifacts are" },
                ),
            )
            .count(count),
        );
    }
}
