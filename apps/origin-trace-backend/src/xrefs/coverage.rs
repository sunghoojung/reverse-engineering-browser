//! What a page could not show: a gap row for each link its selection names
//! that the store does not hold, and how much of the store the scan read.
use serde_json::{Value, json};

use crate::{count_text::plural, session_completeness::files::SAMPLES_LEFT_TO_RECORDING};

use super::{
    PassFacts,
    plan::Plan,
    row::{gap, unsigned},
};

/// The `coverage.reason` of a read that its deadline stopped.
pub(super) const SCAN_DEADLINE_REASON: &str = "scan-deadline";

pub(super) fn gaps_for(plan: &Plan, facts: &PassFacts) -> [Vec<Value>; 2] {
    let mut gaps = [Vec::new(), Vec::new()];
    match plan {
        Plan::Unresolved { .. } => {}
        Plan::Request { root, .. } => {
            let parent = unsigned(&root["parent_event_id"]);
            if parent != 0 && !facts.parent_found {
                gaps[0].push(gap(
                    "parent-not-retained",
                    "Parent event not retained",
                    format!("Event {parent} is named as the parent but is not retained."),
                ));
            }
            if root["type"] == "memory_cache_reuse" {
                gaps[0].push(gap(
                    "no-initiator-stack",
                    "No initiator recorded",
                    "A memory-cache reuse makes no request, so it has no initiator.".to_owned(),
                ));
                if unsigned(&root["initiator_process_id"]) != 0 && !facts.source_found {
                    let named = unsigned(&root["initiator_request_id"]);
                    gaps[0].push(match facts.source_mismatch {
                        Some(reason) => gap(
                            "reused-source-not-this-load",
                            "Reused request not identified",
                            format!(
                                "Blink names request {named} of this renderer, but the retained request of that ID {}, so it is not this resource's load: the renderer's process ID may have been reused within the session.",
                                if reason == "host_differs" {
                                    "was requested from another host"
                                } else {
                                    "started after this reuse"
                                }
                            ),
                        ),
                        None => gap(
                            "reused-source-not-retained",
                            "Reused request not retained",
                            "The request whose response Blink reused is not retained.".to_owned(),
                        ),
                    });
                }
            } else if unsigned(&root["initiator_process_id"]) == 0 && parent == 0 {
                gaps[0].push(gap(
                    "no-initiator-stack",
                    "No initiator recorded",
                    "This request carries no renderer initiator or parent event. No caller is inferred.".to_owned(),
                ));
            } else if unsigned(&root["initiator_process_id"]) != 0 && !facts.initiator_found {
                gaps[0].push(gap(
                    "initiator-not-retained",
                    "Initiator not retained",
                    "The renderer initiator named by this request is not retained.".to_owned(),
                ));
            }
        }
        Plan::Api { root, .. } => {
            let parent = unsigned(&root["parent_event_id"]);
            if parent == 0 {
                gaps[0].push(gap(
                    "no-dispatch-sample",
                    "No dispatch sample for this call",
                    "The selected call has no recorded parent event. No caller is inferred."
                        .to_owned(),
                ));
            } else if !facts.parent_found {
                gaps[0].push(gap(
                    "parent-not-retained",
                    "Parent event not retained",
                    format!("Event {parent} is named as the parent but is not retained."),
                ));
            }
        }
        Plan::Artifact {
            creator,
            creator_id,
            wasm,
            wasm_note,
            ..
        } => {
            if let Some(note) = wasm_note {
                gaps[0].push(gap(
                    "static-inspection-unavailable",
                    "Module not inspected",
                    note.clone(),
                ));
            }
            if *creator_id == 0 {
                gaps[0].push(gap(
                    "no-creator-event",
                    "No creator event recorded",
                    "The manifest names no creator event for this artifact.".to_owned(),
                ));
            } else if creator.is_none() {
                gaps[0].push(gap(
                    "creator-not-retained",
                    "Creator event not retained",
                    format!("Event {creator_id} created this artifact but is not retained."),
                ));
            }
            if wasm.as_ref().is_some_and(|module| module.target.is_some()) {
                if !facts.saw_samples {
                    gaps[0].push(gap(
                        "no-dispatch-samples",
                        "No dispatch samples for this module",
                        if facts.samples_recorded {
                            SAMPLES_LEFT_TO_RECORDING.to_owned()
                        } else {
                            "No native Wasm observation names this module, so dynamic callers are unknown.".to_owned()
                        },
                    ));
                }
                for reason in &facts.saw_gap_reasons {
                    gaps[0].push(gap(
                        "sampler-unavailable",
                        "Sampler limit recorded",
                        reason.clone(),
                    ));
                }
                if wasm.as_ref().is_some_and(|module| module.target_is_import) {
                    gaps[1].push(gap(
                        "no-function-body",
                        "Imported function",
                        "An imported function has no body in this module, so it has no outgoing calls.".to_owned(),
                    ));
                }
            }
        }
        Plan::VmHandler {
            samples,
            sample_count,
            omissions,
            ..
        } => {
            if samples.is_empty() {
                gaps[0].push(gap(
                    "no-dispatch-samples",
                    "No dispatch samples for this handler",
                    "No retained sample names this handler, so no guest position or host link is shown.".to_owned(),
                ));
            } else if *sample_count > samples.len() as u64 || !omissions.is_empty() {
                gaps[0].push(gap(
                    "dispatch-sample-retention-limit",
                    "Dispatch samples outnumber retained samples",
                    format!(
                        "{} accepted and {} retained for this handler.",
                        plural(*sample_count, "sample was", "samples were"),
                        samples.len()
                    ),
                ));
            }
        }
    }
    gaps
}

pub(super) fn coverage_document(facts: &PassFacts, snapshot: u64, unresolved_plan: bool) -> Value {
    let complete = !facts.stopped_deadline;
    let mut coverage = json!({
        "status": if complete { "complete" } else { "partial" },
        "scanned_bytes": if unresolved_plan { 0 } else { facts.scanned_end }.to_string(),
        "snapshot_bytes": snapshot.to_string(),
        "malformed_records": facts.malformed,
    });
    if !complete {
        coverage["reason"] = json!(SCAN_DEADLINE_REASON);
    }
    coverage
}
