use crate::{
    count_text::plural,
    error::{Error, Result},
    evidence, validation,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(test)]
mod retained;
mod walk;

#[cfg(test)]
pub use retained::{Retained, build_with_bodies};
pub(crate) use walk::trace;

pub type Reference = (String, u32, String);
/// Raw request body bytes keyed by the retained event that carries them.
pub type RequestBodies = BTreeMap<Reference, RetainedBody>;

/// A request body the trace can search, or why it cannot: a retained body
/// that could not be read whole is a named gap, never a silent miss.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetainedBody {
    Read(Vec<u8>),
    Unread(String),
}
// Stored edge relations in priority order. The two invocation relations are
// exact identities drawn by the broker's index (protocol/native-js-invocation-v1.md).
const RELATIONS: [&str; 6] = [
    "parent_event",
    "request_initiator",
    "request_lifecycle",
    "artifact_request",
    "issued_during_invocation",
    "invocation_settlement",
];
const SOURCES: [&str; 8] = [
    "canvas",
    "webgl",
    "web_audio",
    "navigator",
    "permissions",
    "storage",
    "webrtc",
    "runtime",
];
pub(crate) fn reference(value: &Value) -> Result<Reference> {
    validation::canonical(&value["session_id"], 64, true, "session_id")?;
    let pid =
        validation::integer(&value["process_id"], "process_id", 0, u64::from(u32::MAX))? as u32;
    validation::canonical(&value["sequence_number"], 64, true, "sequence_number")?;
    Ok((
        value["session_id"].as_str().unwrap().into(),
        pid,
        value["sequence_number"].as_str().unwrap().into(),
    ))
}
/// What a JavaScript invocation record says, without its binary payload: an
/// invocation ID, a state, a kind and a length. Digests are never shown here.
fn invocation_value(value: &Value) -> Option<String> {
    const KINDS: [&str; 14] = [
        "integer",
        "number",
        "string",
        "symbol",
        "undefined",
        "null",
        "boolean",
        "BigInt",
        "object",
        "function",
        "array",
        "ArrayBuffer",
        "view",
        "promise",
    ];
    let kind = |k: u8| KINDS.get(usize::from(k).wrapping_sub(1)).copied();
    match value["type"].as_str()? {
        "js_invocation_start" => {
            let start = crate::js_invocation::start(value)?;
            Some(format!(
                "invocation {} started at site {} with {} argument(s){}",
                start.invocation_id,
                start.site_slot,
                start.argument_count,
                match (start.parent_invocation_id, start.parent_unknown) {
                    (0, true) => ", parent unknown".to_owned(),
                    (0, false) => String::new(),
                    (parent, _) => format!(", inside invocation {parent}"),
                }
            ))
        }
        "js_invocation_settle" => {
            let settle = crate::js_invocation::settle(value)?;
            Some(format!(
                "invocation {} {}: {}{}{}",
                settle.invocation_id,
                if settle.fulfilled {
                    "fulfilled"
                } else {
                    "rejected"
                },
                kind(settle.value_kind)?,
                if settle.value_length != 0 {
                    format!(", length {}", settle.value_length)
                } else {
                    String::new()
                },
                if settle.digest.is_some() {
                    ", digest retained"
                } else {
                    ""
                }
            ))
        }
        "js_invocation_request" => {
            let request = crate::js_invocation::request(value)?;
            Some(if request.inside {
                format!(
                    "request started inside invocation {}",
                    request.invocation_id
                )
            } else {
                "request started outside script while an invocation was open".to_owned()
            })
        }
        _ => None,
    }
}
fn overflow_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("fixed overflow field"),
    )
}
/// V8's kV8MaxWasmModuleSize bounds an identity's module offset, as it does a
/// full observation's (include/reb/wasm_dispatch.hpp kWasmModuleByteOffsetLimit).
const WASM_MODULE_OFFSET_LIMIT: u32 = 1 << 30;
/// Compact identity for a Wasm execution its sample window refused: a budget,
/// a sample policy or, from the next paired Brave build, a module the
/// renderer's artifact credit could not take. None is a malformed record,
/// which the caller rejects instead of showing the bytes as text.
fn overflow_summary(value: &Value) -> Option<String> {
    let kind = value["type"].as_str()?;
    let indirect = kind == "wasm_indirect_overflow";
    if !indirect && kind != "wasm_dispatch_overflow" {
        return None;
    }
    // An artifact id or a parent would present this identity as a full observation.
    if value["artifact_id"] != "0" || value["parent_event_id"] != "0" {
        return None;
    }
    let payload = value["payload"].as_str()?;
    let bytes = hex::decode(payload).ok()?;
    let size = if indirect { 40 } else { 32 };
    if bytes.len() != size
        || value["payload_size"] != size
        || u16::from_le_bytes(bytes[0..2].try_into().ok()?) != 1
        || u16::from_le_bytes(bytes[2..4].try_into().ok()?) != size as u16
        || bytes[5] != 0
    {
        return None;
    }
    if indirect {
        if u64::from_le_bytes(bytes[32..40].try_into().ok()?) != 0 {
            return None;
        }
    } else if overflow_u32(&bytes, 28) != 0 {
        return None;
    }
    let record_kind = bytes[4];
    let ring = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let omitted_at = if indirect { 28 } else { 24 };
    let omitted = overflow_u32(&bytes, omitted_at);
    let label = if indirect {
        "call_indirect"
    } else {
        "br_table"
    };
    if record_kind == 2 {
        if ring != 0 || omitted == 0 || bytes[8..omitted_at].iter().any(|byte| *byte != 0) {
            return None;
        }
        return Some(format!(
            "Wasm {label} overflow omitted {} past the ring. Not a full observation.",
            plural(omitted, "identity", "identities")
        ));
    }
    let limit = 16 * 1024 * 1024;
    let function = overflow_u32(&bytes, 8);
    let offset = overflow_u32(&bytes, 12);
    if record_kind != 1
        || omitted != 0
        || ring >= 32
        || function >= limit
        || !(8..WASM_MODULE_OFFSET_LIMIT).contains(&offset)
    {
        return None;
    }
    if !indirect {
        let selector = overflow_u32(&bytes, 16);
        let arms = overflow_u32(&bytes, 20);
        if arms >= limit {
            return None;
        }
        return Some(format!(
            "Wasm br_table overflow identity: function {function}, byte {offset}, selector {selector}, arms {arms}, ring {ring}. Not a full observation."
        ));
    }
    let table = overflow_u32(&bytes, 16);
    let slot = overflow_u32(&bytes, 20);
    let resolution = overflow_u32(&bytes, 24);
    let name =
        ["resolved", "null", "out-of-bounds", "foreign", "unresolved"].get(resolution as usize)?;
    if table >= limit {
        return None;
    }
    Some(format!(
        "Wasm call_indirect overflow identity: caller {function}, byte {offset}, table {table}, slot {slot}, resolution {name}, ring {ring}. Not a full observation."
    ))
}
fn step(value: &Value, relation: &str, confidence: &str) -> Result<Value> {
    let (session, pid, sequence) = reference(value)?;
    if !matches!(value["protocol_version"].as_u64(), Some(2 | 3))
        || !(SOURCES.contains(&value["category"].as_str().unwrap_or(""))
            || ["artifact", "network", "vm", "wasm"]
                .contains(&value["category"].as_str().unwrap_or("")))
    {
        return Err(Error::bad("Origin trace input contains a malformed event"));
    }
    validation::text(&value["type"], "Event operation", 256, false, false)?;
    for field in ["monotonic_time_ns", "frame_id", "artifact_id", "request_id"] {
        validation::canonical(&value[field], 64, false, field)?;
    }
    let payload = value["payload"].as_str().unwrap_or("");
    let decoded = hex::decode(payload)
        .map_err(|_| Error::bad("Origin trace input contains a malformed event payload"))?;
    if payload.len() > 256
        || value["payload_encoding"] != "hex"
        || value["payload_size"] != decoded.len()
    {
        return Err(Error::bad(
            "Origin trace input contains a malformed event payload",
        ));
    }
    let text = match value["type"].as_str() {
        Some(kind) if kind.starts_with("js_invocation_") => invocation_value(value)
            .ok_or_else(|| Error::bad("Origin trace input contains a malformed event payload"))?,
        Some("wasm_dispatch_overflow" | "wasm_indirect_overflow") => overflow_summary(value)
            .ok_or_else(|| Error::bad("Origin trace input contains a malformed event payload"))?,
        _ => binary_record_summary(value, decoded.len())
            .unwrap_or_else(|| String::from_utf8_lossy(&decoded).into_owned()),
    };
    Ok(
        json!({"event":{"session_id":session,"process_id":pid,"sequence_number":sequence},"monotonic_time_ns":value["monotonic_time_ns"],"category":value["category"],"operation":value["type"],"frame_id":value["frame_id"],"artifact_id":value["artifact_id"],"request_id":value["request_id"],"relation":relation,"confidence":confidence,"value":text}),
    )
}
// Request target, body, response body, header and cookie records are fixed
// binary layouts (protocol/native-network-v2.md and v3), not text. A step names
// the record instead of decoding it, so no NUL or control byte reads as captured
// text; Traffic decodes their fields.
fn binary_record_summary(value: &Value, size: usize) -> Option<String> {
    let operation = value["type"].as_str()?;
    let network = value["category"] == "network"
        && matches!(
            operation,
            "request_target"
                | "request_body"
                | "response_body"
                | "request_headers"
                | "response_headers"
                | "cookie_list"
                | "script_cookie"
                | "request_initiator_stack"
                | "script_identity"
                | "navigation_initiator_stack"
                | "navigation_initiator_link"
                | "async_task_stack"
                | "request_watch_match"
                | "websocket_recorder"
                | "websocket_opened"
                | "websocket_messages"
                | "websocket_closed"
        );
    let observation = value["category"] == "runtime"
        && matches!(
            operation,
            "listener_dispatch"
                | "timer_observation"
                | "csp_violation"
                | "exception_observation"
                | "dom_mutation"
        );
    let where_shown = if network {
        "Traffic shows its fields"
    } else {
        "decoded on read"
    };
    (network || observation).then(|| {
        format!(
            "Binary {operation} record, {}, not shown as text; {where_shown}",
            plural(size, "byte", "bytes")
        )
    })
}
fn gap(reason: &str, after: usize, detail: &str) -> Value {
    json!({"reason":reason,"after_step":after,"detail":detail})
}
/// Raw request bodies retained under sensitive capture for `request_id`, keyed
/// by the browser request record each belongs to. Native network v2
/// (protocol/native-network-v2.md) writes a `request_body` record as a child
/// of that request record; for a captured body its `artifact_id` names a
/// sensitive `request_body` artifact, capture origin `network_request`, whose
/// creator is that record. Only that exact pairing and verified bytes count;
/// anything else is no body, never a guess. Without request content capture
/// no body is retained and this is empty.
#[cfg(test)]
pub fn retained_request_bodies(
    events: &[Value],
    artifacts: &[Value],
    request_id: &str,
    root: &Path,
) -> RequestBodies {
    let by_id = |id: &Value| {
        let mut matching = artifacts
            .iter()
            .filter(|artifact| artifact["artifact_id"] == *id);
        match (matching.next(), matching.next()) {
            (Some(artifact), None) => Some(artifact.clone()),
            _ => None,
        }
    };
    request_bodies(events, by_id, request_id, root)
}
fn request_bodies(
    events: &[Value],
    artifact: impl Fn(&Value) -> Option<Value>,
    request_id: &str,
    root: &Path,
) -> RequestBodies {
    let mut bodies = RequestBodies::new();
    for event in events {
        if event["type"] != "request_body"
            || event["category"] != "network"
            || event["request_id"] != request_id
            || event["artifact_id"] == "0"
            || event["parent_event_id"] == "0"
        {
            continue;
        }
        let Some(artifact) = artifact(&event["artifact_id"]).filter(|artifact| {
            artifact["kind"] == "request_body"
                && artifact["capture_origin"] == "network_request"
                && artifact["creator_event_id"] == event["sequence_number"]
                && artifact["session_id"] == event["session_id"]
        }) else {
            continue;
        };
        let (Some(session), Some(process), Some(parent)) = (
            event["session_id"].as_str(),
            event["process_id"].as_u64(),
            event["parent_event_id"].as_str(),
        ) else {
            continue;
        };
        // The body is read whole, whatever its size; a read that fails is
        // reported at trace time as the value_flow_unsearched gap.
        let body = match evidence::read(root, &artifact) {
            Ok(bytes) => RetainedBody::Read(bytes),
            Err(error) => RetainedBody::Unread(error.message),
        };
        bodies.insert((session.into(), process as u32, parent.into()), body);
    }
    bodies
}

/// What a trace reads, by identity: the slices of a test or a shared case,
/// or the indexes of a session's stores (`event_index`).
pub trait Evidence {
    /// Every event carrying this request ID, gap markers excluded.
    fn request_events(&mut self, request_id: &str) -> Result<Vec<Value>>;
    /// The event with this identity. An identity names one record, so more
    /// than one is malformed evidence.
    fn event(&mut self, reference: &Reference) -> Result<Option<Value>>;
    /// The file the observed relationships are read from, when it is not
    /// there: no event has an edge then, whatever the session recorded.
    fn missing_edge_store(&self) -> Option<String> {
        None
    }
    /// The edges whose source is this identity, each validated.
    fn edges_from(&mut self, reference: &Reference) -> Result<Vec<Value>>;
    /// The `js_invocation_settle` events of one stream.
    fn settles(&mut self, session: &str, process: u32) -> Result<Vec<Value>>;
    /// Queue-drop markers recorded in one stream.
    fn drop_markers(&mut self, session: &str, process: u32) -> Result<u64>;
    /// A sentence for each store with lines that could not be read.
    fn unreadable(&self) -> &[String] {
        &[]
    }
    /// The manifest record of one artifact.
    fn artifact(&mut self, id: &str) -> Result<Option<Value>>;
}

/// Checks one stored edge record; a malformed edge refuses the trace.
pub(crate) fn validate_edge(edge: &Value) -> Result<Reference> {
    validation::fields(
        edge,
        &[
            "protocol_version",
            "session_id",
            "from_process_id",
            "from_sequence_number",
            "to_process_id",
            "to_sequence_number",
            "relation",
            "confidence",
            "request_id",
            "artifact_id",
        ],
        "Origin trace edge",
    )?;
    if edge["protocol_version"] != 1
        || !RELATIONS.contains(&edge["relation"].as_str().unwrap_or(""))
        || !["observed", "correlated"].contains(&edge["confidence"].as_str().unwrap_or(""))
    {
        return Err(Error::bad("Origin trace store contains a malformed edge"));
    }
    for field in ["session_id", "from_sequence_number", "to_sequence_number"] {
        validation::canonical(&edge[field], 64, true, field)?;
    }
    for field in ["request_id", "artifact_id"] {
        validation::canonical(&edge[field], 64, false, field)?;
    }
    let from = validation::integer(
        &edge["from_process_id"],
        "from_process_id",
        0,
        u64::from(u32::MAX),
    )? as u32;
    let to = validation::integer(
        &edge["to_process_id"],
        "to_process_id",
        0,
        u64::from(u32::MAX),
    )? as u32;
    if from == to && edge["from_sequence_number"] == edge["to_sequence_number"] {
        return Err(Error::bad("Origin trace store contains a self edge"));
    }
    Ok((
        edge["session_id"].as_str().unwrap().into(),
        from,
        edge["from_sequence_number"].as_str().unwrap().into(),
    ))
}

/// Checks a queue-drop gap marker; a named capture-limit gap is not one. A
/// named gap carries its reason, not a drop count, in its own sequence slot:
/// a sampling limit of its own category that Traffic already leaves out, so a
/// request trace neither counts it as queue loss nor refuses over it.
pub(crate) fn drop_marker(event: &Value) -> Result<Option<Reference>> {
    let key = reference(event)?;
    if event["type"] != "gap" || crate::event_window::named_gap(event).is_some() {
        return Ok(None);
    }
    let marker = step(event, "trace_target", "observed")?;
    validation::canonical(&marker["value"], 64, true, "Gap drop count")?;
    if event["payload_truncated"] != false {
        return Err(Error::bad("Origin trace input contains a malformed gap"));
    }
    Ok(Some(key))
}

/// Traces `request_id` back through `evidence`, reading the raw request
/// bodies value flow searches from `artifact_root`. A set `cancelled` stops
/// the body search.
pub fn build(
    evidence: &mut impl Evidence,
    request_id: &str,
    session_id: Option<&str>,
    root_process: Option<u32>,
    root_sequence: Option<&str>,
    artifact_root: &Path,
    cancelled: &AtomicBool,
) -> Result<Value> {
    check_selectors(request_id, session_id, root_process, root_sequence)?;
    let events = evidence.request_events(request_id)?;
    let mut records = BTreeMap::new();
    for event in &events {
        if event["type"] == "request_body" && event["artifact_id"] != "0" {
            let id = event["artifact_id"].as_str().unwrap_or("0").to_owned();
            let record = evidence.artifact(&id)?;
            records.insert(id, record);
        }
    }
    let bodies = request_bodies(
        &events,
        |id| records.get(id.as_str().unwrap_or("0")).cloned().flatten(),
        request_id,
        artifact_root,
    );
    trace(
        evidence,
        &bodies,
        request_id,
        session_id,
        root_process,
        root_sequence,
        cancelled,
    )
}

pub(crate) fn check_selectors(
    request_id: &str,
    session_id: Option<&str>,
    root_process: Option<u32>,
    root_sequence: Option<&str>,
) -> Result<()> {
    validation::canonical(&json!(request_id), 64, false, "request_id")?;
    if let Some(session) = session_id {
        validation::canonical(&json!(session), 64, true, "session_id")?;
    }
    if root_process.is_some() != root_sequence.is_some() {
        return Err(Error::bad(
            "Root process ID and sequence number must be supplied together",
        ));
    }
    if let Some(sequence) = root_sequence {
        validation::canonical(&json!(sequence), 64, false, "root_sequence_number")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
