//! Which rows one event adds to a selection's incoming and outgoing lists,
//! by the selection's plan.
use serde_json::Value;

use super::{
    Direction, PassFacts, Sink,
    plan::Plan,
    row::{Row, event_row, operation, pretty, text_id, unsigned},
    wasm::classify_wasm,
};
use crate::store_scan::same_session;

const HOST_CATEGORIES: [&str; 9] = [
    "canvas",
    "webgl",
    "web_audio",
    "navigator",
    "permissions",
    "storage",
    "webrtc",
    "network",
    "runtime",
];

const HOST_TYPES: [&str; 9] = [
    "api_call",
    "property_read",
    "request_started",
    "request_initiated",
    "request_redirected",
    "response_started",
    "response_completed",
    "request_completed",
    "request_failed",
];

pub(super) fn host_event(event: &Value) -> bool {
    HOST_CATEGORIES.contains(&event["category"].as_str().unwrap_or(""))
        && HOST_TYPES.contains(&event["type"].as_str().unwrap_or(""))
}

fn dispatch_sample(event: &Value) -> bool {
    matches!(
        event["type"].as_str(),
        Some("wasm_dispatch_observation" | "wasm_indirect_observation" | "wasm_guest_dispatch")
    )
}

/// Emits one event's rows. A resumed page sees an already complete
/// `link_parents`; the first pass builds it, because a parent record always
/// precedes its children in the append-only store.
pub(super) fn classify_event(
    plan: &Plan,
    event: &mut Value,
    facts: &mut PassFacts,
    sinks: &mut [Sink; 2],
    needle: &str,
) {
    let emit = |sinks: &mut [Sink; 2], direction: Direction, row: Row<'_>| {
        sinks[direction.index()].push(&row, direction, needle);
    };
    match plan {
        Plan::Unresolved { .. } => {}
        Plan::Request { root, session, .. } => {
            if !same_session(event, *session) || event["type"] == "gap" {
                return;
            }
            let root_process = unsigned(&root["process_id"]);
            let root_sequence = unsigned(&root["sequence_number"]);
            let process = unsigned(&event["process_id"]);
            let sequence = unsigned(&event["sequence_number"]);
            if process == root_process && sequence == root_sequence {
                return;
            }
            let label = pretty(event["type"].as_str().unwrap_or("event"));
            let parent = unsigned(&root["parent_event_id"]);
            if process == root_process && sequence == parent {
                facts.parent_found = true;
                let (kind, name) = if dispatch_sample(event) {
                    ("host_link", format!("Dispatch sample {sequence}"))
                } else {
                    ("parent_event", label.clone())
                };
                let detail = format!(
                    "recorded parent · {} · {}",
                    event["category"].as_str().unwrap_or(""),
                    event["type"].as_str().unwrap_or("")
                );
                emit(sinks, Direction::In, event_row(kind, name, detail, event));
                return;
            }
            let initiator_process = unsigned(&root["initiator_process_id"]);
            let initiator_request = unsigned(&root["initiator_request_id"]);
            if initiator_process != 0
                && process == initiator_process
                && unsigned(&event["request_id"]) == initiator_request
                && event["type"] == "request_initiated"
            {
                // A version 2 memory_cache_reuse names, in those fields, the
                // request whose response Blink reused, not an initiator
                // (protocol/native-network-v3.md).
                if root["type"] == "memory_cache_reuse" {
                    // A renderer request ID names a request only within its
                    // process, which can be reused within the session: the
                    // source must have the reuse's host and have started first.
                    let source_host = hex::decode(event["payload"].as_str().unwrap_or(""))
                        .ok()
                        .and_then(|bytes| {
                            crate::request_index::network_target(
                                &crate::request_index::payload_text(&bytes),
                                "request_initiated",
                            )
                        })
                        .map(|(_, host)| host)
                        .unwrap_or_default();
                    let reuse_host = crate::request_index::reuse_host(root).unwrap_or_default();
                    let class = root["scheme_class"].as_u64().unwrap_or(0) as u8;
                    let mismatch = if crate::request_index::reuse_host_differs(
                        class,
                        &reuse_host,
                        &source_host,
                    ) {
                        Some("host_differs")
                    } else {
                        (unsigned(&event["monotonic_time_ns"])
                            > unsigned(&root["monotonic_time_ns"]))
                        .then_some("started_after")
                    };
                    if mismatch.is_some() {
                        facts.source_mismatch = facts.source_mismatch.or(mismatch);
                        return;
                    }
                    facts.source_found = true;
                    let detail = format!(
                        "renderer process {process} · request {initiator_request} · Blink reused its response"
                    );
                    emit(
                        sinks,
                        Direction::In,
                        event_row(
                            "reused_response",
                            "Reused response of".to_owned(),
                            detail,
                            event,
                        ),
                    );
                    return;
                }
                facts.initiator_found = true;
                let detail = format!("renderer process {process} · request {initiator_request}");
                emit(
                    sinks,
                    Direction::In,
                    event_row(
                        "request_initiator",
                        "Renderer request".to_owned(),
                        detail,
                        event,
                    ),
                );
                return;
            }
            if process == root_process
                && event["category"] == "network"
                && unsigned(&event["request_id"]) == unsigned(&root["request_id"])
            {
                facts.link_parents.insert((process, sequence));
                let status = event["status_code"].as_u64().unwrap_or(0);
                let detail = if status == 0 {
                    "no status recorded".to_owned()
                } else {
                    format!("status {status}")
                };
                emit(
                    sinks,
                    Direction::Out,
                    event_row("request_event", label, detail, event),
                );
                return;
            }
            let parent_of = unsigned(&event["parent_event_id"]);
            if process == root_process && parent_of == root_sequence {
                let detail = format!("child event · {}", event["category"].as_str().unwrap_or(""));
                emit(
                    sinks,
                    Direction::Out,
                    event_row("child_event", label, detail, event),
                );
                return;
            }
            if event["type"] == "artifact_captured"
                && facts.link_parents.contains(&(process, parent_of))
            {
                let detail = format!("artifact {}", text_id(&event["artifact_id"]));
                emit(
                    sinks,
                    Direction::Out,
                    event_row(
                        "response_artifact",
                        "Captured response".to_owned(),
                        detail,
                        event,
                    ),
                );
            }
        }
        Plan::Api {
            root,
            session,
            category,
            event_type,
            payload,
            script_names,
            ..
        } => {
            if !same_session(event, *session) || event["type"] == "gap" {
                return;
            }
            let process = unsigned(&event["process_id"]);
            let sequence = unsigned(&event["sequence_number"]);
            let root_process = unsigned(&root["process_id"]);
            let root_sequence = unsigned(&root["sequence_number"]);
            let is_root = process == root_process && sequence == root_sequence;
            if process == root_process && sequence == unsigned(&root["parent_event_id"]) {
                facts.parent_found = true;
                let (kind, name) = if dispatch_sample(event) {
                    ("host_link", format!("Dispatch sample {sequence}"))
                } else {
                    (
                        "parent_event",
                        pretty(event["type"].as_str().unwrap_or("event")),
                    )
                };
                let detail = format!(
                    "direct parent · {}",
                    event["category"].as_str().unwrap_or("")
                );
                emit(sinks, Direction::In, event_row(kind, name, detail, event));
            }
            if !is_root
                && process == root_process
                && unsigned(&event["parent_event_id"]) == root_sequence
            {
                let name = pretty(event["type"].as_str().unwrap_or("event"));
                let detail = format!("child event · {}", event["category"].as_str().unwrap_or(""));
                emit(
                    sinks,
                    Direction::Out,
                    event_row("child_event", name, detail, event),
                );
            }
            if event["category"] == category.as_str()
                && event["type"] == event_type.as_str()
                && event["payload"] == *payload
            {
                let frame = text_id(&event["frame_id"]);
                let artifact = text_id(&event["artifact_id"]);
                let caller = if artifact == "0" {
                    format!("frame {frame}")
                } else {
                    script_names
                        .get(&artifact)
                        .unwrap_or_else(|| format!("artifact {artifact}"))
                };
                let detail = if artifact == "0" {
                    format!("no script recorded · tab {}", text_id(&event["tab_id"]))
                } else {
                    format!(
                        "frame {frame} · tab {} · artifact {artifact}",
                        text_id(&event["tab_id"])
                    )
                };
                let name = if is_root {
                    format!("{caller} (selected call)")
                } else {
                    caller
                };
                let kind = if event_type == "api_call" {
                    "call"
                } else {
                    "read"
                };
                emit(sinks, Direction::In, event_row(kind, name, detail, event));
            }
        }
        Plan::Artifact {
            session,
            artifact,
            wasm,
            ..
        } => {
            if !same_session(event, *session) {
                return;
            }
            let target = wasm.as_ref().and_then(|module| module.target);
            if let Some(target) = target {
                classify_wasm(
                    event,
                    *artifact,
                    target,
                    wasm.as_ref().expect("target"),
                    facts,
                    sinks,
                    needle,
                );
                return;
            }
            if event["type"] == "gap" || unsigned(&event["artifact_id"]) != *artifact {
                return;
            }
            let name = operation(event);
            let detail = format!(
                "{} · {}",
                event["category"].as_str().unwrap_or(""),
                event["type"].as_str().unwrap_or("")
            );
            emit(
                sinks,
                Direction::Out,
                event_row("artifact_use", name, detail, event),
            );
        }
        Plan::VmHandler {
            session, parents, ..
        } => {
            if !same_session(event, *session) || !host_event(event) {
                return;
            }
            let key = (
                unsigned(&event["process_id"]),
                unsigned(&event["parent_event_id"]),
            );
            if !parents.contains(&key) {
                return;
            }
            let name = operation(event);
            let detail = format!(
                "dispatch parent {} · {}",
                key.1,
                event["category"].as_str().unwrap_or("")
            );
            emit(
                sinks,
                Direction::Out,
                event_row("host_link", name, detail, event),
            );
        }
    }
}
