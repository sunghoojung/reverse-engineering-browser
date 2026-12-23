//! What a named gap says is missing. Its count is what the gap's own markers
//! count, which is lost records for most reasons and something else for some:
//! a sampling window that filled is one marker, however many executions it
//! left out. A cause says what it counts, so a count is never read as records
//! it does not count.
use super::{Cause, Certainty, plural};
use crate::{
    event_window::NamedGap,
    session_summary::{counts_windows, excluded_by_filter},
};
use serde_json::json;

pub(super) fn cause(gap: &NamedGap) -> Cause {
    let (count, reason) = (gap.count, gap.reason.as_str());
    let windows = counts_windows(reason);
    if excluded_by_filter(reason) {
        return filtered(gap, windows);
    }
    let (unit, message) = if windows {
        (
            "sampling_windows",
            format!(
                "Wasm executions were left out in {} ({reason}). The count is the windows, not the executions{}.",
                plural(count, "sampling window", "sampling windows"),
                omitted_counts(reason)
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
    of(gap, "named_gap", Certainty::Loss, message, unit)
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
fn filtered(gap: &NamedGap, windows: bool) -> Cause {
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
    let message = format!(
        "This session's own sample policy left out {left_out} ({}). This is a named exclusion, not a loss.",
        gap.reason
    );
    of(
        gap,
        "sample_policy_excluded",
        Certainty::Exclusion,
        message,
        unit,
    )
}

/// Where the executions a window left out are counted. Only the `br_table`
/// and `call_indirect` streams keep them, and not for a site left out by a
/// sample policy.
fn omitted_counts(reason: &str) -> &'static str {
    let counted = reason.ends_with("_budget_incomplete") || reason.ends_with("_module_backlog");
    if counted && reason.starts_with("native_wasm_dispatch_") {
        ": get_events with type=wasm_dispatch_overflow gives those as omitted_count"
    } else if counted && reason.starts_with("native_wasm_indirect_") {
        ": get_events with type=wasm_indirect_overflow gives those as omitted_count"
    } else {
        ""
    }
}
