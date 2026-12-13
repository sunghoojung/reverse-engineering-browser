//! Native dispatch samples and dispatch-budget gaps decoded from fixed
//! 128-byte VM payloads. A sample is kept only when its record matches the
//! interpreter artifact, and its PC units are instruction indexes only when an
//! exact typed owned-fixture marker vouches for them.
use super::{event_identity, event_payload_versions, event_reference};
use crate::evidence;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn event_payload(event: &Value, kind: &str) -> Option<Vec<u8>> {
    event_payload_versions(event, kind, &[1])
}

pub(crate) struct DispatchBudgetLoss {
    pub artifact_id: String,
    pub session_id: String,
    pub navigation_id: String,
    pub frame_id: String,
    pub dropped: u64,
}

/// A vm gap names a dispatch-budget loss when its artifact id is the interpreter
/// and its payload is the decimal observation count. Queue-full gaps leave the
/// artifact id at zero and stay ordinary capture gaps.
pub(crate) fn dispatch_budget_loss(event: &Value) -> Option<DispatchBudgetLoss> {
    if event["category"] != "vm" || event["type"] != "gap" {
        return None;
    }
    let artifact = event.get("artifact_id")?;
    if !evidence::canonical(artifact, 64, true) {
        return None;
    }
    let payload = hex::decode(event["payload"].as_str()?).ok()?;
    if payload.is_empty()
        || payload.len() > 20
        || payload[0] == b'0'
        || !payload.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let dropped = std::str::from_utf8(&payload).ok()?.parse::<u64>().ok()?;
    if dropped == 0 {
        return None;
    }
    Some(DispatchBudgetLoss {
        artifact_id: artifact.as_str()?.to_owned(),
        session_id: event["session_id"].as_str()?.to_owned(),
        navigation_id: event["navigation_id"].as_str()?.to_owned(),
        frame_id: event["frame_id"].as_str()?.to_owned(),
        dropped,
    })
}

fn read_u64(payload: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        payload[offset..offset + 8]
            .try_into()
            .expect("fixed payload range"),
    )
}

pub(super) fn sample(
    event: &Value,
    artifact: &Value,
    invocations: &BTreeMap<(String, u32, String), &Value>,
) -> Option<Value> {
    if ["artifact_id", "session_id", "navigation_id", "frame_id"]
        .iter()
        .any(|key| event[*key] != artifact[*key])
    {
        return None;
    }
    let caller = match event["type"].as_str()? {
        "vm_dispatch_report" => {
            crate::vm_dispatch_input::report_reference(event)?;
            let value = event.get("dispatch_provenance")?;
            if !crate::vm_dispatch_input::provenance(value, artifact) {
                return None;
            }
            Some(value)
        }
        "vm_dispatch_sample" if event.get("dispatch_provenance").is_none() => None,
        _ => return None,
    };
    let payload = event_payload(event, event["type"].as_str()?)?;
    let finding = read_u64(&payload, 24);
    let investigation = read_u64(&payload, 32);
    let interpreter = read_u64(&payload, 40);
    let bytecode = read_u64(&payload, 48);
    if payload[20..24].iter().any(|byte| *byte != 0)
        || finding == 0
        || investigation == 0
        || interpreter == 0
        || interpreter.to_string() != artifact["artifact_id"].as_str()?
        || (caller.is_some() && bytecode != 0)
        || payload[56] != 0
        || payload[58..].iter().any(|byte| *byte != 0)
    {
        return None;
    }
    let u32_at = |offset| {
        u32::from_le_bytes(
            payload[offset..offset + 4]
                .try_into()
                .expect("sample range"),
        )
    };
    let mut result = json!({
        "event":event_reference(event),
        "instruction_pointer":u32_at(4), "instruction_pointer_units":"unknown",
        "opcode":u32_at(8), "handler_index":u32_at(12), "sample_index":u32_at(16),
        "operand_count":payload[57], "finding_id":finding.to_string(),
        "investigation_id":investigation.to_string(), "interpreter_artifact_id":interpreter.to_string(),
        "bytecode_artifact_id":bytecode.to_string(), "invocation_id":null, "invocation_event":null,
    });
    if let Some(provenance) = caller {
        result["provenance"] = provenance.clone();
        return Some(result);
    }
    if let Some(parent) = event["parent_event_id"].as_str() {
        let mut identity = event_identity(event)?;
        identity.2 = parent.into();
        if let Some(marker) = invocations.get(&identity)
            && [
                "artifact_id",
                "session_id",
                "navigation_id",
                "frame_id",
                "process_id",
            ]
            .iter()
            .all(|key| marker[*key] == event[*key])
            && parent.parse::<u64>().ok()?
                < event["sequence_number"].as_str()?.parse::<u64>().ok()?
            && bytecode != 0
            && let Some(bytes) = event_payload(marker, "vm_finding")
        {
            let label_size = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as usize;
            // This exact typed native marker declares only owned fixture units.
            // A label alone, a nearby timestamp, or shared frame is insufficient.
            if bytes[4..8] == [3, 0, 1, 4]
                && label_size <= 40
                && bytes[10..24].iter().all(|byte| *byte == 0)
                && read_u64(&bytes, 24) == finding
                && read_u64(&bytes, 32) == investigation
                && read_u64(&bytes, 40) != 0
                && read_u64(&bytes, 48) == bytecode
                && bytes[56..72].iter().all(|byte| *byte == 0)
                && bytes[72 + label_size..].iter().all(|byte| *byte == 0)
                && matches!(
                    &bytes[72..72 + label_size],
                    b"owned-register-v1" | b"owned-stack-v1"
                )
            {
                result["instruction_pointer_units"] = json!("instruction-index");
                result["invocation_id"] = json!(read_u64(&bytes, 40).to_string());
                result["invocation_event"] = event_reference(marker);
            }
        }
    }
    Some(result)
}
