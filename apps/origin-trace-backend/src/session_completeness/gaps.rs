//! What a named gap says is missing. Its count is what the gap's own markers
//! count, which is lost records for most reasons and something else for some:
//! a sampling window that filled is one marker, however many executions it
//! left out. A cause says what it counts, so a count is never read as records
//! it does not count.
use super::{Cause, Certainty, plural};
use crate::{
    event_index::{RefusedExecutions, refused_executions_told},
    event_window::NamedGap,
    session_summary::{counts_windows, excluded_by_filter},
};
use serde_json::json;

/// The cause a named gap is. When it counts windows, `refused` has what the
/// session's windows refused, which it adds for as much as the records say.
pub(super) fn cause(gap: &NamedGap, refused: &[RefusedExecutions; 2]) -> Cause {
    let (count, reason) = (gap.count, gap.reason.as_str());
    let windows = counts_windows(reason);
    let (executions, told) = if windows {
        refused_executions_told(refused, reason)
    } else {
        Default::default()
    };
    if excluded_by_filter(reason) {
        return with_executions(filtered(gap, windows, &told), executions);
    }
    let (unit, message) = if windows {
        (
            "sampling_windows",
            format!(
                "Wasm executions were left out in {} ({reason}). The count is the windows, not the executions. {told}",
                plural(count, "sampling window", "sampling windows"),
            ),
        )
    } else if reason == "native_guest_module_backlog" {
        (
            "guest_adapter_configurations",
            format!(
                "Records of {} were not kept ({reason}). The count is the configurations, not the records.",
                plural(
                    count,
                    "guest adapter configuration",
                    "guest adapter configurations"
                )
            ),
        )
    } else if let Some(held) = lost_last_counts(reason) {
        (
            "renderer_processes",
            format!(
                "{} ended with {held} ({reason}). The count is the processes, not what they held.",
                plural(count, "renderer process", "renderer processes")
            ),
        )
    } else if reason == "service_worker_page_decision_unshared" {
        (
            "evicted_answers",
            format!(
                "The two halves of a service worker's request may disagree on whether they are recorded, {} ({reason}). The count is the answers one half did not find, not the records.",
                plural(count, "time", "times")
            ),
        )
    } else {
        (
            "records",
            format!(
                "{} not kept ({reason}). The store holds a gap marker for each.",
                if count == 1 {
                    format!("1 {} record was", gap.category)
                } else {
                    format!("{count} {} records were", gap.category)
                }
            ),
        )
    };
    with_executions(
        of(gap, "named_gap", Certainty::Loss, message, unit),
        executions,
    )
}

/// What a renderer process kept for a later record of its own and took with it
/// (protocol/native-stream-end-v1.md, The last counts).
fn lost_last_counts(reason: &str) -> Option<&'static str> {
    match reason {
        "native_script_cookie_reads_unwritten" => Some("cookie reads that no record counts"),
        "native_vm_step_counts_unwritten" => {
            Some("VM steps it had left out and that no record counts")
        }
        "native_gap_reasons_unwritten" => {
            Some("reasons for gaps that a full queue had refused and no record names")
        }
        _ => None,
    }
}

fn with_executions(cause: Cause, executions: Option<u64>) -> Cause {
    match executions {
        Some(count) => cause.with("stream_executions_left_out", json!(count.to_string())),
        None => cause,
    }
}

fn of(
    gap: &NamedGap,
    code: &'static str,
    certainty: Certainty,
    message: String,
    unit: &str,
) -> Cause {
    Cause::new(code, certainty, message)
        .count(gap.count)
        .with("category", json!(gap.category))
        .with("reason", json!(gap.reason))
        .with("unit", json!(unit))
}

/// What the researcher's own sample policy left out: a setting of the session,
/// so it is an exclusion and never makes a verdict `incomplete`.
fn filtered(gap: &NamedGap, windows: bool, told: &str) -> Cause {
    let (unit, left_out) = if windows {
        (
            "sampling_windows",
            format!(
                "Wasm executions in {}",
                plural(gap.count, "sampling window", "sampling windows")
            ),
        )
    } else {
        (
            "records",
            format!(
                "{} {} {}",
                gap.count,
                gap.category,
                if gap.count == 1 { "record" } else { "records" }
            ),
        )
    };
    let mut message = format!(
        "This session's own sample policy left out {left_out} ({}). This is a named exclusion, not a loss.",
        gap.reason
    );
    if !told.is_empty() {
        message = format!("{message} {told}");
    }
    of(
        gap,
        "sample_policy_excluded",
        Certainty::Exclusion,
        message,
        unit,
    )
}
