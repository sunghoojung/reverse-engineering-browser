//! The shape a stop record must have before the verdict reads a number from
//! it. A group that is missing, a field of the wrong type or a state nobody
//! writes is a record that cannot be used: a missing counter is never zero,
//! because zero would say "nothing was lost" about a writer that said nothing.
use serde_json::Value;

/// What a field must hold.
#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    Bool,
    /// A non-negative whole number.
    Count,
    Text,
    /// One of these strings.
    OneOf(&'static [&'static str]),
    /// An object with these fields.
    Group(&'static [Field]),
    /// An object, or null when the writer has none; its fields are not read.
    ObjectOrNull,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Field(pub &'static str, pub Kind);

/// The broker's reasons for stopping (`EndingName` in services/event-broker).
pub(super) const BROKER_REASONS: &[&str] = &[
    "end_of_stream",
    "stop_signal",
    "session_expired",
    "store_write_error",
    "read_error",
    "authentication_rejected",
    "session_mismatch",
    "truncated_input",
];

/// Why the broker read on after a stop: the session is ending and the browser
/// with it, capture was stopped while the browser carries on, or the session's
/// deadline passed.
pub(super) const DRAIN_KINDS: &[&str] = &["session_end", "capture_stop", "deadline"];

/// The receiver's reasons for stopping.
pub(super) const RECEIVER_REASONS: &[&str] = &[
    "end_of_input",
    "stop_signal",
    "accept_error",
    "invalid_input",
];

const DURABILITY: Kind =
    Kind::Group(&[Field("synced", Kind::Bool), Field("full_sync", Kind::Bool)]);

/// The broker's record from before it counted named gaps apart: every one of
/// them is also in its `queue_drops`, with the weight of one drop.
pub(super) const BROKER_SCHEMA_V1: &str = "reb-broker-stop-v1";
pub(super) const BROKER_SCHEMA: &str = "reb-broker-stop-v2";

/// The counter `BROKER_SCHEMA` adds to `BROKER_STOPPED`.
pub(super) const BROKER_NAMED_GAPS: &[Field] = &[Field(
    "counters",
    Kind::Group(&[Field("named_gaps", Kind::Count)]),
)];

/// What a broker stop record holds once the broker has stopped.
pub(super) const BROKER_STOPPED: &[Field] = &[
    Field("clean", Kind::Bool),
    Field("reason", Kind::OneOf(BROKER_REASONS)),
    Field("detail", Kind::Text),
    Field("mode", Kind::OneOf(&["standard_input", "socket"])),
    Field("session_id", Kind::Text),
    Field("browser_connected", Kind::Bool),
    Field(
        "connection",
        Kind::Group(&[
            Field("authenticated", Kind::Bool),
            Field("records_received", Kind::Count),
        ]),
    ),
    Field(
        "drain",
        Kind::Group(&[
            Field("attempted", Kind::Bool),
            Field("completed", Kind::Bool),
            Field("kind", Kind::OneOf(DRAIN_KINDS)),
            Field("browser_open", Kind::Bool),
            Field("records", Kind::Count),
            Field("stream_ends", Kind::Count),
            Field("partial_bytes", Kind::Count),
        ]),
    ),
    Field(
        "stores",
        Kind::Group(&[
            Field("events_bytes", Kind::Count),
            Field("events_lines", Kind::Count),
            Field("origin_trace_lines", Kind::Count),
            Field("request_signal_lines", Kind::Count),
        ]),
    ),
    Field("durability", DURABILITY),
    Field(
        "counters",
        Kind::Group(&[
            Field("accepted", Kind::Count),
            Field("invalid", Kind::Count),
            Field("refusals_recorded", Kind::Count),
            Field("category_rejected", Kind::Count),
            Field("expired", Kind::Count),
            Field("sequence_gaps", Kind::Count),
            Field("sequence_gaps_saturated", Kind::Bool),
            Field("queue_drops", Kind::Count),
            Field("queue_drops_saturated", Kind::Bool),
            Field("sequence_tracking_evictions", Kind::Count),
            Field("evicted", Kind::Count),
            Field("stream_ends", Kind::Count),
        ]),
    ),
    Field("origin_trace_index", Kind::ObjectOrNull),
    Field("request_signal_index", Kind::ObjectOrNull),
];

/// What a receiver stop record holds once the receiver has stopped.
pub(super) const RECEIVER_STOPPED: &[Field] = &[
    Field("clean", Kind::Bool),
    Field("reason", Kind::OneOf(RECEIVER_REASONS)),
    Field("detail", Kind::Text),
    Field("mode", Kind::OneOf(&["standard_input", "socket"])),
    Field("session_id", Kind::Text),
    Field(
        "streams",
        Kind::Group(&[
            Field("opened", Kind::Count),
            Field("finished", Kind::Count),
            Field("aborted", Kind::Count),
            Field("abandoned", Kind::Count),
            Field("open_at_stop", Kind::Count),
            Field("dropped_after_refusal", Kind::Count),
        ]),
    ),
    Field(
        "artifacts",
        Kind::Group(&[
            Field("accepted", Kind::Count),
            // The whole manifest, earlier runs included, so the store can be
            // checked for the artifacts an earlier run acknowledged too.
            Field("manifest_bytes", Kind::Count),
        ]),
    ),
    Field(
        "refusals",
        Kind::Group(&[
            Field("invalid", Kind::Count),
            Field("sensitive_rejected", Kind::Count),
            Field("conflicts", Kind::Count),
            Field("io_errors", Kind::Count),
            Field("disk_reserve", Kind::Count),
        ]),
    ),
    Field("recovery", RECEIVER_RECOVERY),
    Field("durability", DURABILITY),
];

/// What a receiver that started and has not stopped holds: the recovery it
/// did, which a killed receiver still reports.
pub(super) const RECEIVER_RUNNING: &[Field] = &[Field("recovery", RECEIVER_RECOVERY)];

const RECEIVER_RECOVERY: Kind = Kind::Group(&[
    Field("removed_stream_files", Kind::Count),
    Field("recovered_manifest_bytes", Kind::Count),
    Field("earlier_runs_killed", Kind::Count),
]);

fn check(value: &Value, fields: &[Field], path: &str, found: &mut Vec<String>) {
    for Field(name, kind) in fields {
        let at = if path.is_empty() {
            (*name).to_owned()
        } else {
            format!("{path}.{name}")
        };
        let Some(field) = value.get(*name) else {
            found.push(format!("{at} is missing"));
            continue;
        };
        match kind {
            Kind::Bool if field.is_boolean() => {}
            Kind::Count if field.is_u64() => {}
            Kind::Text if field.is_string() => {}
            Kind::OneOf(names) => match field.as_str() {
                Some(text) if names.contains(&text) => {}
                Some(_) => found.push(format!("{at} is not a value the writer uses")),
                None => found.push(format!("{at} is not text")),
            },
            Kind::Group(inner) if field.is_object() => check(field, inner, &at, found),
            Kind::ObjectOrNull if field.is_object() || field.is_null() => {}
            Kind::Bool => found.push(format!("{at} is not true or false")),
            Kind::Count => found.push(format!("{at} is not a whole number")),
            Kind::Text => found.push(format!("{at} is not text")),
            Kind::Group(_) | Kind::ObjectOrNull => found.push(format!("{at} is not an object")),
        }
    }
}

/// Every way `record` falls short of `fields`, named by path. Empty when it
/// has them all.
pub(super) fn problems(record: &Value, fields: &[Field]) -> Vec<String> {
    let mut found = Vec::new();
    check(record, fields, "", &mut found);
    found
}

/// The problems as one sentence part, a few named and the rest counted.
pub(super) fn describe(found: &[String]) -> String {
    const NAMED: usize = 4;
    let mut text = found
        .iter()
        .take(NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if found.len() > NAMED {
        text.push_str(&format!("; and {} more", found.len() - NAMED));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stopped() -> Value {
        json!({
            "clean": true, "reason": "stop_signal", "detail": "", "mode": "socket",
            "session_id": "7", "browser_connected": false,
            "connection": {"authenticated": true, "records_received": 5},
            "drain": {"attempted": true, "completed": true, "kind": "session_end",
                "browser_open": false, "records": 0, "stream_ends": 0, "partial_bytes": 0},
            "stores": {"events_bytes": 1000, "events_lines": 5, "origin_trace_lines": 0,
                "request_signal_lines": 0},
            "durability": {"synced": true, "full_sync": true},
            "counters": {"accepted": 5, "invalid": 0, "refusals_recorded": 0,
                "category_rejected": 0, "expired": 0, "sequence_gaps": 0,
                "sequence_gaps_saturated": false, "queue_drops": 0,
                "queue_drops_saturated": false, "sequence_tracking_evictions": 0, "evicted": 0,
                "stream_ends": 1},
            "origin_trace_index": null, "request_signal_index": null,
        })
    }

    #[test]
    fn a_whole_record_has_no_problems() {
        assert!(problems(&stopped(), BROKER_STOPPED).is_empty());
    }

    #[test]
    fn a_missing_group_a_missing_field_and_a_wrong_type_are_each_named() {
        let mut record = stopped();
        record.as_object_mut().unwrap().remove("drain");
        assert_eq!(problems(&record, BROKER_STOPPED), ["drain is missing"]);
        let mut record = stopped();
        record["counters"]
            .as_object_mut()
            .unwrap()
            .remove("queue_drops");
        assert_eq!(
            problems(&record, BROKER_STOPPED),
            ["counters.queue_drops is missing"]
        );
        for (path, value) in [
            ("counters.queue_drops", json!("7")),
            ("counters.queue_drops", json!(-1)),
            ("counters.queue_drops", json!(1.5)),
            ("counters.queue_drops", json!(null)),
            ("durability.synced", json!("true")),
            ("stores.events_bytes", json!("x")),
        ] {
            let mut record = stopped();
            let (group, name) = path.split_once('.').unwrap();
            record[group][name] = value;
            assert_eq!(problems(&record, BROKER_STOPPED).len(), 1, "{path}");
        }
        let mut record = stopped();
        record["reason"] = json!("exploded");
        assert_eq!(
            problems(&record, BROKER_STOPPED),
            ["reason is not a value the writer uses"]
        );
        let mut record = stopped();
        record["drain"] = json!(7);
        assert_eq!(
            problems(&record, BROKER_STOPPED),
            ["drain is not an object"]
        );
    }

    #[test]
    fn a_describe_names_a_few_and_counts_the_rest() {
        let found: Vec<String> = (0..6)
            .map(|index| format!("field{index} is missing"))
            .collect();
        let text = describe(&found);
        assert!(
            text.contains("field3 is missing") && text.ends_with("and 2 more"),
            "{text}"
        );
    }
}
