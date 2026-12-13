//! Physical native Wasm observations, never inferred guest ISA or guest-PC samples.
use super::native_module::Module;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Observations {
    pub rows: Vec<Value>,
    pub count: u64,
    pub invalid: u64,
    /// Records for a module whose section structure did not decode. They are
    /// neither accepted nor rejected and stay visible as an omission.
    pub undecodable: u64,
    counts: BTreeMap<(u32, Option<u32>), u64>,
}

/// Envelope rules shared by both physical streams: exact artifact scope, no
/// parent event, and canonical native identities. A walked direct caller lives
/// in the dispatch payload. It is not parent_event_id.
fn envelope(event: &Value, artifact: &Value) -> bool {
    !(event["protocol_version"] != 3
        || event["payload_size"] != 128
        || event["payload_encoding"] != "hex"
        || event["payload_truncated"] != false
        || ["artifact_id", "session_id", "navigation_id", "frame_id"]
            .iter()
            .any(|key| event[*key] != artifact[*key])
        || event.get("dispatch_provenance").is_some()
        || event["parent_event_id"] != "0"
        || event["flags"].as_u64().is_none_or(|v| v != 0)
        || event["thread_id"]
            .as_u64()
            .is_none_or(|v| v == 0 || v > u32::MAX as u64)
        || !crate::evidence::canonical(&event["monotonic_time_ns"], 64, true)
        || !crate::evidence::canonical(&event["frame_id"], 64, true)
        || !crate::evidence::canonical(&event["artifact_id"], 64, true))
}

const LIMIT: u32 = 16 * 1024 * 1024;
/// V8's kV8MaxWasmModuleSize: no module, so no byte offset in one, is larger
/// (include/reb/wasm_dispatch.hpp kWasmModuleByteOffsetLimit).
const OFFSET_LIMIT: u32 = 1 << 30;
/// A sample index is its configuration's ordinal for one stream. `u32::MAX`
/// stays the execution outcome's no-sample value.
const LAST_SAMPLE_INDEX: u32 = u32::MAX - 1;
const RESOLUTIONS: [&str; 5] = ["resolved", "null", "out-of-bounds", "foreign", "unresolved"];

struct DispatchPayload {
    function_index: u32,
    module_byte_offset: u32,
    selector: u32,
    table_count: u32,
    sample_index: u32,
    js_invocation_state: u8,
    js_invocation_id: u32,
    /// `None` on payload versions 1 and 2: those bytes were reserved, so the
    /// caller was not observed. Version 3 always sets this.
    direct_caller: Option<DirectCaller>,
}

#[derive(Clone, Copy)]
enum DirectCaller {
    Unknown,
    SameInstance(u32),
}

fn direct_caller_value(caller: DirectCaller) -> Value {
    match caller {
        DirectCaller::Unknown => json!({"kind":"unknown","function_index":null}),
        DirectCaller::SameInstance(index) => {
            json!({"kind":"same-instance","function_index":index})
        }
    }
}

struct IndirectPayload {
    function_index: u32,
    module_byte_offset: u32,
    table_index: u32,
    slot: u32,
    callee_function_index: u32,
    resolution: &'static str,
    sample_index: u32,
    js_invocation_state: u8,
    js_invocation_id: u32,
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("fixed payload"))
}

/// Little-endian version of a 128-byte observation whose size field is 128.
/// Indirect observations know versions 1 and 2. Dispatch version 3 is decoded
/// by `decode_dispatch_payload` and is not a version-2 prefix: a zero caller
/// there is unknown, which versions 1 and 2 do not record.
fn supported_observation_version(bytes: &[u8]) -> Option<u16> {
    if bytes.len() != 128 {
        return None;
    }
    let version = u16::from_le_bytes([bytes[0], bytes[1]]);
    let size = u16::from_le_bytes([bytes[2], bytes[3]]);
    (size == 128 && matches!(version, 1 | 2)).then_some(version)
}

/// Field map of a `wasm_dispatch_observation` payload. The opcode workspace and
/// event queries both use this function, so the offsets stay in one place.
/// `None` rejects the bytes: unknown version, nonzero reserved bytes, a broken
/// invocation context, or a bound the wire contract refuses. No module is read.
fn decode_dispatch_payload(bytes: &[u8]) -> Option<DispatchPayload> {
    if bytes.len() != 128 {
        return None;
    }
    let version = u16::from_le_bytes([bytes[0], bytes[1]]);
    let size = u16::from_le_bytes([bytes[2], bytes[3]]);
    if size != 128 || !matches!(version, 1..=3) {
        return None;
    }
    // Version 2 stores the JavaScript invocation context at bytes 24..32.
    // Version 1 reserved those bytes and decodes as not observed.
    let (state, invocation) = crate::js_invocation::wasm_context(bytes, 2, 24)?;
    let direct_caller = if version < 3 {
        if bytes[32..].iter().any(|byte| *byte != 0) {
            return None;
        }
        None
    } else if bytes[33..36].iter().any(|byte| *byte != 0)
        || bytes[40..].iter().any(|byte| *byte != 0)
    {
        return None;
    } else {
        let index = u32_at(bytes, 36);
        match bytes[32] {
            0 if index == 0 => Some(DirectCaller::Unknown),
            1 if index < LIMIT => Some(DirectCaller::SameInstance(index)),
            _ => return None,
        }
    };
    let fields = DispatchPayload {
        function_index: u32_at(bytes, 4),
        module_byte_offset: u32_at(bytes, 8),
        selector: u32_at(bytes, 12),
        table_count: u32_at(bytes, 16),
        sample_index: u32_at(bytes, 20),
        js_invocation_state: state,
        js_invocation_id: invocation,
        direct_caller,
    };
    (fields.function_index < LIMIT
        && (8..OFFSET_LIMIT).contains(&fields.module_byte_offset)
        && fields.table_count < LIMIT
        && fields.sample_index <= LAST_SAMPLE_INDEX)
        .then_some(fields)
}

/// Field map of a `wasm_indirect_observation` payload. Same rejection rules as
/// `decode_dispatch_payload`, plus an unknown resolution or a callee on an
/// entry that did not resolve. `resolution` is the enum name.
fn decode_indirect_payload(bytes: &[u8]) -> Option<IndirectPayload> {
    supported_observation_version(bytes)?;
    // Version 2 stores the JavaScript invocation context at bytes 32..40.
    let (state, invocation) = crate::js_invocation::wasm_context(bytes, 2, 32)?;
    if bytes[40..].iter().any(|byte| *byte != 0) {
        return None;
    }
    let resolution = *RESOLUTIONS.get(u32_at(bytes, 24) as usize)?;
    let fields = IndirectPayload {
        function_index: u32_at(bytes, 4),
        module_byte_offset: u32_at(bytes, 8),
        table_index: u32_at(bytes, 12),
        slot: u32_at(bytes, 16),
        callee_function_index: u32_at(bytes, 20),
        resolution,
        sample_index: u32_at(bytes, 28),
        js_invocation_state: state,
        js_invocation_id: invocation,
    };
    let resolved = fields.resolution == "resolved";
    (fields.function_index < LIMIT
        && (8..OFFSET_LIMIT).contains(&fields.module_byte_offset)
        && fields.table_index < LIMIT
        && fields.callee_function_index < LIMIT
        && fields.sample_index <= LAST_SAMPLE_INDEX
        && (resolved || fields.callee_function_index == 0))
        .then_some(fields)
}

fn observation(event: &Value, artifact: &Value, module: &mut Module<'_>) -> Option<Value> {
    if !envelope(event, artifact) {
        return None;
    }
    let bytes = super::event_payload_versions(event, "wasm_dispatch_observation", &[1, 2, 3])?;
    let fields = decode_dispatch_payload(&bytes)?;
    if module.function(fields.function_index).is_none_or(|facts| {
        facts.br_tables.get(&fields.module_byte_offset) != Some(&fields.table_count)
    }) {
        return None;
    }
    if let Some(DirectCaller::SameInstance(index)) = fields.direct_caller
        && index as usize >= module.function_count()
    {
        return None;
    }
    let mut row = json!({"event":super::event_reference(event),"monotonic_time_ns":event["monotonic_time_ns"],"function_index":fields.function_index,"module_byte_offset":fields.module_byte_offset,
        "selector":fields.selector,"table_count":fields.table_count,"sample_index":fields.sample_index,"selected_arm":fields.selector.min(fields.table_count),"is_default":fields.selector >= fields.table_count});
    if let Some(context) =
        crate::js_invocation::context_row(fields.js_invocation_state, fields.js_invocation_id)
    {
        row["js_invocation"] = context;
    }
    if let Some(caller) = fields.direct_caller {
        row["direct_caller"] = direct_caller_value(caller);
    }
    Some(row)
}

pub(super) fn collect(
    artifact: &Value,
    mut module: Option<&mut Module<'_>>,
    events: &[Value],
) -> Observations {
    let mut output = Observations::default();
    if artifact["kind"] != "wasm" {
        return output;
    }
    // The caller verified the artifact digest and deduplicated event identities.
    for event in events.iter().filter(|e| {
        e["type"] == "wasm_dispatch_observation" && e["artifact_id"] == artifact["artifact_id"]
    }) {
        let Some(module) = module.as_deref_mut() else {
            output.undecodable += 1;
            continue;
        };
        let Some(row) = observation(event, artifact, module) else {
            output.invalid += 1;
            continue;
        };
        output.count += 1;
        let offset = row["module_byte_offset"].as_u64().expect("offset") as u32;
        let selector = (!row["is_default"].as_bool().expect("default"))
            .then(|| row["selector"].as_u64().expect("selector") as u32);
        *output.counts.entry((offset, selector)).or_default() += 1;
        if output.rows.len() < super::MAX_SAMPLES {
            output.rows.push(row);
        }
    }
    output
}

/// Accepted call_indirect observations. Only `resolved` names a callee in
/// this module's function index space.
#[derive(Default)]
pub(super) struct IndirectObservations {
    pub rows: Vec<Value>,
    pub count: u64,
    pub invalid: u64,
    pub undecodable: u64,
}

fn indirect_observation(event: &Value, artifact: &Value, module: &mut Module<'_>) -> Option<Value> {
    if !envelope(event, artifact) {
        return None;
    }
    let bytes = super::event_payload_versions(event, "wasm_indirect_observation", &[1, 2])?;
    let fields = decode_indirect_payload(&bytes)?;
    let resolved = fields.resolution == "resolved";
    if resolved && fields.callee_function_index as usize >= module.function_count() {
        return None;
    }
    let &(site_table, tail) = module
        .function(fields.function_index)?
        .call_indirects
        .get(&fields.module_byte_offset)?;
    if site_table != fields.table_index {
        return None;
    }
    let mut row = json!({"event":super::event_reference(event),"monotonic_time_ns":event["monotonic_time_ns"],
        "function_index":fields.function_index,"module_byte_offset":fields.module_byte_offset,
        "instruction":if tail {"return_call_indirect"} else {"call_indirect"},"table_index":fields.table_index,"slot":fields.slot,
        "resolution":fields.resolution,"callee_function_index":resolved.then_some(fields.callee_function_index),"sample_index":fields.sample_index});
    if let Some(context) =
        crate::js_invocation::context_row(fields.js_invocation_state, fields.js_invocation_id)
    {
        row["js_invocation"] = context;
    }
    Some(row)
}

/// Decoded `wasm_observation` for an event query. `None` means the record is
/// not a complete observation; the caller reports that as invalid and does not
/// fill any field. This does not open a module or an opcode workspace. The
/// envelope checks are the ones C++, Python and JavaScript apply before the
/// payload: these records are protocol 3, category `vm`, and flags 0.
pub(super) fn query_observation(event: &Value) -> Option<Value> {
    if event["protocol_version"] != 3
        || event["category"] != "vm"
        || event["flags"].as_u64() != Some(0)
        || event["payload_encoding"] != "hex"
        || event["payload_size"] != 128
        || event["payload_truncated"] != false
    {
        return None;
    }
    let text = event["payload"].as_str()?;
    if text.len() != 256 {
        return None;
    }
    let bytes = hex::decode(text).ok()?;
    match event["type"].as_str()? {
        "wasm_dispatch_observation" => decode_dispatch_payload(&bytes).map(|fields| {
            let mut row = json!({"status":"decoded","function_index":fields.function_index,"module_byte_offset":fields.module_byte_offset,
                "selector":fields.selector,"table_count":fields.table_count,"sample_index":fields.sample_index,
                "js_invocation_state":fields.js_invocation_state,"js_invocation_id":fields.js_invocation_id});
            if let Some(caller) = fields.direct_caller {
                row["direct_caller"] = direct_caller_value(caller);
            }
            row
        }),
        "wasm_indirect_observation" => decode_indirect_payload(&bytes).map(|fields| {
            json!({"status":"decoded","function_index":fields.function_index,"module_byte_offset":fields.module_byte_offset,
                "table_index":fields.table_index,"slot":fields.slot,"callee_function_index":fields.callee_function_index,
                "resolution":fields.resolution,"sample_index":fields.sample_index,
                "js_invocation_state":fields.js_invocation_state,"js_invocation_id":fields.js_invocation_id})
        }),
        _ => None,
    }
}

/// Decoded `wasm_overflow` for an event query. `None` means the record is not
/// a valid compact identity; the caller reports that as invalid and does not
/// fill any field. This does not open a module. Artifact id and parent event
/// id must be zero: this record does not invent either.
pub(super) fn query_overflow(event: &Value) -> Option<Value> {
    let indirect = event["type"] == "wasm_indirect_overflow";
    if event["type"] != "wasm_dispatch_overflow" && !indirect {
        return None;
    }
    let size = if indirect { 40 } else { 32 };
    if event["protocol_version"] != 3
        || event["category"] != "vm"
        || event["flags"].as_u64() != Some(0)
        || event["payload_encoding"] != "hex"
        || event["payload_size"] != size
        || event["payload_truncated"] != false
        || event["artifact_id"] != "0"
        || event["parent_event_id"] != "0"
    {
        return None;
    }
    let text = event["payload"].as_str()?;
    if text.len() != size * 2 {
        return None;
    }
    let bytes = hex::decode(text).ok()?;
    if bytes.len() != size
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
    } else if u32::from_le_bytes(bytes[28..32].try_into().ok()?) != 0 {
        return None;
    }
    let record_kind = bytes[4];
    let ring = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let omitted_at = if indirect { 28 } else { 24 };
    let omitted = u32::from_le_bytes(bytes[omitted_at..omitted_at + 4].try_into().ok()?);
    if record_kind == 2 {
        if ring != 0 || omitted == 0 || bytes[8..omitted_at].iter().any(|byte| *byte != 0) {
            return None;
        }
        return Some(json!({"status":"decoded","kind":"omitted","omitted_count":omitted}));
    }
    let limit = 16 * 1024 * 1024;
    let function = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let offset = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    if record_kind != 1
        || omitted != 0
        || ring >= 32
        || function >= limit
        || !(8..OFFSET_LIMIT).contains(&offset)
    {
        return None;
    }
    if !indirect {
        let selector = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
        let arms = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
        if arms >= limit {
            return None;
        }
        return Some(
            json!({"status":"decoded","kind":"identity","ring_index":ring,
            "function_index":function,"module_byte_offset":offset,"selector":selector,"arm_count":arms}),
        );
    }
    let table = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
    let slot = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
    let resolution = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
    let name =
        ["resolved", "null", "out-of-bounds", "foreign", "unresolved"].get(resolution as usize)?;
    if table >= limit {
        return None;
    }
    Some(
        json!({"status":"decoded","kind":"identity","ring_index":ring,"function_index":function,
        "module_byte_offset":offset,"table_index":table,"slot":slot,"resolution":name}),
    )
}

pub(super) fn collect_indirect(
    artifact: &Value,
    mut module: Option<&mut Module<'_>>,
    events: &[Value],
) -> IndirectObservations {
    let mut output = IndirectObservations::default();
    if artifact["kind"] != "wasm" {
        return output;
    }
    // The caller verified the artifact digest and deduplicated event identities.
    for event in events.iter().filter(|e| {
        e["type"] == "wasm_indirect_observation" && e["artifact_id"] == artifact["artifact_id"]
    }) {
        let Some(module) = module.as_deref_mut() else {
            output.undecodable += 1;
            continue;
        };
        let Some(row) = indirect_observation(event, artifact, module) else {
            output.invalid += 1;
            continue;
        };
        output.count += 1;
        if output.rows.len() < super::MAX_SAMPLES {
            output.rows.push(row);
        }
    }
    output
}

impl Observations {
    pub fn attach(&self, handlers: &mut [Value]) {
        for handler in handlers {
            let Some(offset) = handler["source"]["byte_offset"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
            else {
                continue;
            };
            let selector = handler["opcode"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok());
            if selector.is_none()
                && !handler["label"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("br_table ") && v.ends_with("default"))
            {
                continue;
            }
            if let Some(count) = self.counts.get(&(offset, selector)) {
                handler["native_wasm_sample_count"] = json!(count);
                handler["state"] = json!("observed");
            }
        }
    }
}

#[cfg(test)]
#[path = "vm_opcode_native_wasm/tests.rs"]
pub(super) mod tests;
