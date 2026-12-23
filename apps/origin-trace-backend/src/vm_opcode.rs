//! The VM opcode workspace document: for each analyzed artifact that has a
//! workspace, its recovered handlers, retained samples, observed claims and
//! linked snapshots, each cited to exact evidence. Children own one stage
//! each; this module keeps the shared event decoders and assembles the
//! versioned document.
use crate::{error::Result, evidence, vm};
use serde_json::{Value, json};

mod evidence_class;
mod gate;
#[path = "vm_opcode_native_guest.rs"]
mod native_guest;
#[path = "vm_opcode_native_js.rs"]
pub(crate) mod native_js;
#[path = "vm_opcode_native_module.rs"]
mod native_module;
#[path = "vm_opcode_native_wasm.rs"]
mod native_wasm;
#[path = "vm_opcode_observed.rs"]
mod observed;
mod samples;
mod snapshots;
mod static_handlers;
#[path = "vm_opcode_wasm.rs"]
mod wasm;
mod workspace;

pub(crate) use samples::dispatch_budget_loss;
pub(crate) use snapshots::{is_snapshot_candidate, validate_snapshot_artifact};
pub(crate) use workspace::{Analysis, Losses, has_workspace, workspace};

/// Puts `wasm_observation` beside the raw payload of a native Wasm dispatch or
/// call_indirect event, and `wasm_overflow` beside an overflow identity. Other
/// events are left alone. A record the shared decoder rejects, including an
/// unknown payload version, is `{status: invalid}` with no fields, not a
/// partial row.
pub(crate) fn annotate_wasm_observations(events: &mut [Value]) {
    for event in events {
        let kind = event.get("type").and_then(Value::as_str);
        let (field, decoded) = match kind {
            Some("wasm_dispatch_observation" | "wasm_indirect_observation") => (
                "wasm_observation",
                native_wasm::query_observation(event)
                    .unwrap_or_else(|| json!({"status": "invalid"})),
            ),
            Some("wasm_dispatch_overflow" | "wasm_indirect_overflow") => (
                "wasm_overflow",
                native_wasm::query_overflow(event).unwrap_or_else(|| json!({"status": "invalid"})),
            ),
            _ => continue,
        };
        if let Some(object) = event.as_object_mut() {
            object.insert(field.to_owned(), decoded);
        }
    }
}

const PRODUCER_VERSION: &str = "2.25.0";
const MAX_SAMPLES: usize = 4096;

fn event_identity(event: &Value) -> Option<(String, u32, String)> {
    if !["session_id", "sequence_number"]
        .iter()
        .all(|key| evidence::canonical(&event[*key], 64, true))
    {
        return None;
    }
    let process = event["process_id"].as_u64()?;
    if process == 0 || process > u64::from(u32::MAX) {
        return None;
    }
    Some((
        event["session_id"].as_str()?.into(),
        process as u32,
        event["sequence_number"].as_str()?.into(),
    ))
}

fn event_reference(event: &Value) -> Value {
    json!({"session_id":event["session_id"], "process_id":event["process_id"],
           "sequence_number":event["sequence_number"]})
}

/// The 128-byte payload of a VM record whose payload version is listed.
fn event_payload_versions(event: &Value, kind: &str, versions: &[u8]) -> Option<Vec<u8>> {
    if event["category"] != "vm"
        || event["type"] != kind
        || !matches!(event["protocol_version"].as_u64(), Some(2 | 3))
        || (event_identity(event).is_none()
            && crate::vm_dispatch_input::report_reference(event).is_none())
        || event
            .get("payload_truncated")
            .is_some_and(|value| value != false)
        || event.get("payload_size").is_some_and(|value| value != 128)
        || event
            .get("payload_encoding")
            .is_some_and(|value| value != "hex")
        || event
            .get("flags")
            .is_some_and(|value| value.as_u64().is_none_or(|flags| flags & 1 != 0))
    {
        return None;
    }
    let text = event["payload"].as_str()?;
    if text.len() != 256 {
        return None;
    }
    let payload = hex::decode(text).ok()?;
    (versions.contains(&payload[0]) && payload[1..4] == [0, 128, 0]).then_some(payload)
}

/// Builds the workspace document. vm::store_documents publishes it with the
/// analysis it names.
/// Every workspace is kept; producers before 2.21.0 kept the first 256.
/// Why the analysis behind it gave no workspace at all.
fn empty_reason(analysis: &Value) -> &'static str {
    let unread = analysis["input_coverage"]["omissions"]
        .as_array()
        .is_some_and(|omissions| {
            omissions.iter().any(|omission| {
                omission["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("artifact-manifest"))
            })
        });
    if unread || analysis["summary"]["failed_count"] != 0 {
        "not-analyzed"
    } else if analysis["summary"]["analyzed_artifacts"] == 0 {
        "nothing-recorded"
    } else {
        "no-interpreter-found"
    }
}

pub(crate) fn document(analysis: &Value, workspaces: Vec<Value>) -> Result<Value> {
    let empty_reason = workspaces.is_empty().then(|| empty_reason(analysis));
    let handler_count = workspaces
        .iter()
        .map(|workspace| workspace["handlers"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let snapshot_count = workspaces
        .iter()
        .map(|workspace| workspace["snapshots"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let sample_count = workspaces
        .iter()
        .filter_map(|workspace| workspace["sample_count"].as_u64())
        .sum::<u64>();
    let unknown_count = workspaces
        .iter()
        .map(|workspace| workspace["unknowns"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let mut document = json!({
        "contract_version": 2,
        "document_kind": "vm-opcode-workspace",
        "capture_mode": analysis["capture_mode"],
        "producer": {"id":"origin-trace-vm-opcode","version":PRODUCER_VERSION},
        "profile_digest": analysis["profile_digest"],
        "analysis_digest": analysis["document_digest"],
        "inputs": {"artifact_manifest_digest":analysis["inputs"]["artifact_manifest_digest"],
            "event_store_digest":analysis["inputs"]["event_store_digest"],
            "capture_provenance_digest":analysis["inputs"]["capture_provenance_digest"]},
        "workspaces": workspaces,
        "summary": {
            "workspace_count": workspaces.len(),
            "handler_count": handler_count,
            "snapshot_count": snapshot_count,
            "sample_count": sample_count,
            "unknown_count": unknown_count,
            "empty_reason": empty_reason,
        },
    });
    document["document_digest"] = json!(vm::digest(&document)?);
    Ok(document)
}

// The C++ golden tests build a real evidence store from native encoder output.
// When the named variable is set, copy that exact store (manifest, events and
// content-addressed blobs) for consumers such as the rendered UI acceptance, so
// they never mirror the fixture by hand.
#[cfg(test)]
fn export_golden_evidence(root: &std::path::Path, variable: &str) {
    let Ok(out) = std::env::var(variable) else {
        return;
    };
    let out = std::path::Path::new(&out);
    std::fs::create_dir_all(out.join("blobs")).unwrap();
    for name in ["manifest.jsonl", "events.jsonl"] {
        std::fs::copy(root.join(name), out.join(name)).unwrap();
    }
    for entry in std::fs::read_dir(root.join("blobs")).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, out.join("blobs").join(path.file_name().unwrap())).unwrap();
    }
}

#[cfg(test)]
mod tests;
